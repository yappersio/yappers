//! Fixed-width protocol identifiers.
//!
//! Construction accepts already generated or derived bytes. The component that
//! owns an identifier's derivation class remains responsible for producing
//! those bytes according to ADR 0001.

use serde::{Deserialize, Serialize};

macro_rules! fixed_id {
    ($(#[$meta:meta])* $name:ident, $len:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; $len]);

        impl $name {
            /// Width of this identifier on the V1 wire.
            pub const BYTE_LEN: usize = $len;

            /// Wraps bytes produced by the identifier's owning derivation.
            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            /// Borrows the exact wire bytes without exposing mutable access.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            /// Returns the exact wire bytes.
            #[must_use]
            pub const fn into_bytes(self) -> [u8; $len] {
                self.0
            }
        }

        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }
    };
}

fixed_id!(
    /// Account identity: raw root Ed25519 public-key bytes.
    AccountId,
    32
);
fixed_id!(
    /// Stable random device identity, independent of device generations.
    DeviceId,
    32
);
fixed_id!(
    /// Raw Iroh endpoint identity bytes.
    IrohEndpointId,
    32
);
fixed_id!(
    /// Domain-separated digest of one complete signed device-route envelope.
    DeviceRouteEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated hash of a device manifest body.
    ManifestId,
    32
);
fixed_id!(
    /// Domain-separated hash of a device encryption public key.
    EncryptionKeyId,
    32
);
fixed_id!(
    /// Domain-separated account-document identity.
    DocumentId,
    32
);
fixed_id!(
    /// Domain-separated synchronization and authorization scope identity.
    ScopeId,
    32
);
fixed_id!(
    /// Domain-separated identity of one encrypted packet revision.
    PacketId,
    32
);
fixed_id!(
    /// Random identity of one immutable content object.
    ContentId,
    32
);
fixed_id!(
    /// Iroh Blobs BLAKE3 hash of one immutable ciphertext object.
    CiphertextBlobHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one canonical Space Blob GET intent.
    SpaceBlobGetIntentDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one validated public room-branding image.
    RoomBrandingId,
    32
);
fixed_id!(
    /// Iroh Blobs BLAKE3 hash of one validated public room-branding image.
    RoomBrandingBlobHash,
    32
);
fixed_id!(
    /// Domain-separated identity of one device source-chain operation.
    OperationId,
    32
);
fixed_id!(
    /// Domain-separated identity of one root-governance operation.
    GovernanceOpId,
    32
);
fixed_id!(
    /// Domain-separated identity of one peer-scoped relationship event.
    RelationshipEventId,
    32
);
fixed_id!(
    /// Domain-separated identity of one relationship freeze-opening record.
    RelationshipFreezeEvidenceId,
    32
);
fixed_id!(
    /// Domain-separated hash of one peer-governance evidence set.
    PeerGovernanceEvidenceSetHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one peer-governance envelope.
    PeerGovernanceEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one deterministic account view.
    AccountViewId,
    32
);
fixed_id!(
    /// Domain-separated identity of one deterministic account view.
    AccountViewCheckpointId,
    32
);
fixed_id!(
    /// Domain-separated public identity of a capability secret.
    CapabilityId,
    32
);
fixed_id!(
    /// Account-stable, domain-separated mailbox inbox identity.
    MailboxInboxId,
    32
);
fixed_id!(
    /// Opaque public rendezvous namespace for same-account recovery.
    RecoveryTopicId,
    32
);
fixed_id!(
    /// Stable logical-delivery identity shared by encrypted revisions.
    DeliveryId,
    16
);
fixed_id!(
    /// Random identity of one friendship request.
    FriendRequestId,
    16
);
fixed_id!(
    /// Authenticated relationship incarnation selector for the public MVP.
    RelationshipEpochId,
    32
);
fixed_id!(
    /// Domain-separated public-MVP request attempt identity from ADR 0055.
    FriendRequestAttemptId,
    32
);
fixed_id!(
    /// Random identity of one pairing session.
    PairingSessionId,
    16
);
fixed_id!(
    /// Random identity of one reliable byte-stream application session.
    StreamSessionId,
    16
);
fixed_id!(
    /// Random identity of one live-audio session.
    AudioSessionId,
    16
);
fixed_id!(
    /// Random correlation identity of one mailbox command stream.
    MailboxRequestId,
    16
);
fixed_id!(
    /// Random identity of one bounded mailbox fetch lease.
    MailboxLeaseId,
    16
);
fixed_id!(
    /// Domain-separated identity of one queued mailbox item.
    MailboxItemId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed catalog request.
    CatalogRequestId,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete device catalog snapshot.
    CatalogId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed catalog page.
    CatalogPageId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed peer-governance request.
    PeerGovernanceRequestId,
    32
);
fixed_id!(
    /// Domain-separated subject binding for one room-session hello.
    RoomSessionAuthoritySubjectId,
    32
);
fixed_id!(
    /// Domain-separated subject binding for one sibling Space recovery hello.
    RoomSiblingAuthoritySubjectId,
    32
);
fixed_id!(
    /// Domain-separated subject binding for one Space Blob preflight hello.
    SpaceBlobPreflightAuthoritySubjectId,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete peer-governance closure.
    PeerGovernanceClosureId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed peer-governance page.
    PeerGovernancePageId,
    32
);
fixed_id!(
    /// Domain-separated identity of one same-account governance request.
    AccountGovernanceRequestId,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete same-account governance closure.
    AccountGovernanceClosureId,
    32
);
fixed_id!(
    /// Domain-separated hash of one signed immutable room genesis envelope.
    RoomId,
    32
);
fixed_id!(
    /// Domain-separated identifier of one signed room author operation.
    RoomOperationId,
    32
);
fixed_id!(
    /// Exact immutable channel-object identity and encrypted-container binding.
    ChannelObjectCommitmentDigest,
    32
);
fixed_id!(
    /// Domain-separated public selector derived from one winning room join-link create operation.
    RoomJoinLinkId,
    32
);
fixed_id!(
    /// Domain-separated commitment of one approval-required room join-link secret.
    RoomJoinLinkSecretCommitment,
    32
);
fixed_id!(
    /// Domain-separated digest of one stable approval-required room join request.
    RoomApprovalJoinRequestDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of one exact target-invite join request context.
    RoomTargetJoinRequestDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one approval-required room join admission wrapper.
    RoomApprovalJoinAdmissionId,
    32
);
fixed_id!(
    /// Domain-separated identity of one approval-required room join denial resolution.
    RoomApprovalJoinDenialResolutionId,
    32
);
fixed_id!(
    /// Domain-separated digest of one complete room-governance frontier.
    RoomGovernanceFrontierDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of the complete sorted room-core head set in an open-join challenge.
    RoomOpenJoinCoreHeadsDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of one canonical open-join challenge.
    RoomOpenJoinChallengeDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of one canonical signed open-join request.
    RoomOpenJoinRequestDigest,
    32
);
fixed_id!(
    /// Domain-separated authority subject for one stranger-safe room-join hello.
    RoomJoinSessionAuthoritySubjectId,
    32
);
fixed_id!(
    /// Domain-separated digest of one room-join transcript.
    RoomJoinSessionTranscriptDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one room channel.
    RoomChannelId,
    32
);
fixed_id!(
    /// Domain-separated identity of one shared room channel category.
    RoomCategoryId,
    32
);
fixed_id!(
    /// Domain-separated identity of one immutable room channel segment.
    RoomSegmentId,
    32
);
fixed_id!(
    /// Domain-separated identity of one exact accepted room segment checkpoint.
    RoomCheckpointId,
    32
);
fixed_id!(
    /// Domain-separated identity of one room Automerge document.
    RoomDocumentId,
    32
);
fixed_id!(
    /// Domain-separated hash of one historical room-sync checkpoint frontier.
    RoomSyncCheckpointHeadsHash,
    32
);
fixed_id!(
    /// Random identity of one room-scoped authority transfer.
    RoomAuthorityTransferId,
    16
);
fixed_id!(
    /// Domain-separated hash of one room authority transfer's author commitments.
    RoomAuthorityTransferCommitmentsHash,
    32
);
fixed_id!(
    /// Domain-separated hash of one room authority transfer author carrier.
    RoomAuthorityTransferAuthorDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one logical room message.
    RoomMessageId,
    32
);
fixed_id!(
    /// Domain-separated identity of one immutable Space message attachment.
    RoomAttachmentId,
    32
);
fixed_id!(
    /// Domain-separated commitment to one canonical Space attachment descriptor.
    RoomAttachmentDescriptorCommitment,
    32
);
fixed_id!(
    /// Domain-separated context binding one Space attachment's device key grants.
    RoomAttachmentKeyGrantContextId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed same-account governance page.
    AccountGovernancePageId,
    32
);
fixed_id!(
    /// Domain-separated hash of one same-account governance evidence set.
    AccountGovernanceEvidenceSetHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one canonical root-governance envelope.
    AccountGovernanceEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed friend authority binding.
    ManifestAuthorityBindingId,
    32
);
fixed_id!(
    /// Domain-separated hash of one friend authority governance evidence set.
    ManifestAuthorityEvidenceSetHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one friend authority governance envelope.
    ManifestAuthorityEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of one complete signed receipt authority subject.
    ReceiptAuthoritySubjectId,
    32
);
fixed_id!(
    /// Exact raw subject bytes selected by an artifact authority carrier kind.
    ArtifactSubjectId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed manifest-refresh request.
    ManifestRefreshRequestId,
    32
);
fixed_id!(
    /// Domain-separated identity of one complete manifest-refresh closure.
    ManifestRefreshClosureId,
    32
);
fixed_id!(
    /// Domain-separated identity of one signed manifest-refresh page.
    ManifestRefreshPageId,
    32
);
fixed_id!(
    /// Domain-separated hash of one manifest-refresh governance evidence set.
    ManifestRefreshEvidenceSetHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one manifest-refresh governance envelope.
    ManifestRefreshEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated digest of the final route card in a manifest refresh.
    ManifestRefreshRouteHash,
    32
);
fixed_id!(
    /// Domain-separated hash of one canonical public Hub Card.
    HubCardHash,
    32
);
fixed_id!(
    /// Domain-separated identity of one public Hub Card governance request.
    HubCardGovernanceBootstrapRequestId,
    32
);
fixed_id!(
    /// Domain-separated identity of one public Hub Card governance anchor.
    HubCardGovernanceBootstrapAnchorId,
    32
);
fixed_id!(
    /// Domain-separated identity of one public Hub Card governance page.
    HubCardGovernanceBootstrapPageId,
    32
);
fixed_id!(
    /// Domain-separated hash of one public Hub Card governance evidence set.
    HubCardGovernanceBootstrapEvidenceSetHash,
    32
);
fixed_id!(
    /// Domain-separated digest of one public Hub Card governance envelope.
    HubCardGovernanceBootstrapEnvelopeDigest,
    32
);
fixed_id!(
    /// Domain-separated public-MVP room partition identity (ADR 0055).
    RoomScopeId,
    32
);
fixed_id!(
    /// Scope and verified causal-frontier commitment, independent of proposer.
    RoomScopeGenerationId,
    32
);
fixed_id!(
    /// Scope, grant incarnation and device-bound writer branch identity.
    RoomScopedWriterLaneId,
    32
);
fixed_id!(
    /// Domain-separated identity of one channel epoch key announcement (ADR 0055 decision 20).
    ChannelKeyEpochId,
    32
);
fixed_id!(
    /// Domain-separated identity of one Space mailbox object: its cleartext
    /// submission fields, nonces and both ciphertexts.
    SpaceMailboxObjectId,
    32
);
fixed_id!(
    /// Random identity of one sender device's monotonic Space mailbox submission lane.
    SpaceMailboxLaneId,
    32
);
fixed_id!(
    /// Opaque keyed cancellation handle a mailbox server matches without
    /// learning the room or channel behind it.
    SpaceMailboxHandle,
    32
);
