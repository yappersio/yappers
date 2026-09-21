use core::fmt;

use hub_core::ids::{
    CiphertextBlobHash, ContentId, RoomAttachmentDescriptorCommitment, RoomAttachmentId,
    RoomBrandingId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId,
};
use serde::{Deserialize, Serialize};

use crate::{RoomBrandingPreparationId, StoreError};

pub const MAX_PHYSICAL_BLOB_RECORDS: usize = 12_256;
pub const MAX_PHYSICAL_BLOB_OWNERS: usize = 200_000;
pub const MAX_PHYSICAL_BLOB_LEASES: usize = 100_000;
pub const MAX_PHYSICAL_BLOB_LEASES_PER_BLOB: usize = 64;
pub const MAX_PHYSICAL_BLOB_BYTES_TOTAL: u64 = 16 * 1024 * 1024 * 1024;
pub const MAX_PHYSICAL_BLOB_LEASE_TTL_MS: u64 = 5 * 60 * 1_000;
pub const PHYSICAL_BLOB_GC_GRACE_MS: u64 = 24 * 60 * 60 * 1_000;
pub const MAX_PHYSICAL_BLOB_GC_CANDIDATES: usize = 256;
pub const MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM: usize = 30_256;
pub const MAX_PHYSICAL_BLOB_TAGS_TOTAL: usize = MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PhysicalBlobKey {
    hash: [u8; 32],
}

impl PhysicalBlobKey {
    #[must_use]
    pub const fn from_bytes(hash: [u8; 32]) -> Self {
        Self { hash }
    }
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.hash
    }
}

impl fmt::Debug for PhysicalBlobKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PhysicalBlobKey([REDACTED])")
    }
}

macro_rules! local_id {
    ($name:ident) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 16]);
        impl $name {
            #[must_use]
            pub const fn from_bytes(bytes: [u8; 16]) -> Self {
                Self(bytes)
            }
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 16] {
                &self.0
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }
    };
}
local_id!(PhysicalBlobLeaseToken);
local_id!(PhysicalBlobGcClaimToken);
local_id!(SpaceAttachmentPreparationId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhysicalBlobOwnerKind {
    Content(ContentId),
    BrandingPreparation {
        branding_id: RoomBrandingId,
        preparation_id: RoomBrandingPreparationId,
    },
    BrandingPin {
        branding_id: RoomBrandingId,
        room_id: RoomId,
        accepted_room_revision: u64,
        promoted_at_ms: u64,
    },
    SpaceAttachmentPreparation {
        attachment_id: RoomAttachmentId,
        descriptor_commitment: RoomAttachmentDescriptorCommitment,
        preparation_id: SpaceAttachmentPreparationId,
    },
    SpaceAttachmentPin {
        accepted_message_operation_id: RoomOperationId,
        attachment_id: RoomAttachmentId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        descriptor_commitment: RoomAttachmentDescriptorCommitment,
        content_id: ContentId,
        ciphertext_blob_hash: CiphertextBlobHash,
        ciphertext_bytes: u64,
        promoted_at_ms: u64,
    },
    /// ADR 0055 plan slice S23b2, owner decision 21: custody for one scoped
    /// ATTACHMENT channel object's imported ciphertext blob. Keyed by the
    /// object's own [`ContentId`] rather than its `RoomOperationId` origin
    /// publication or its raw ciphertext hash -- see
    /// `hub_app::scoped_room::attachment_authoring`'s own doc comment for the
    /// full justification, in short: `content_id` is deterministically
    /// derivable from the attachment's `ChannelObjectIdentity` before the
    /// origin publication is even signed (unlike the operation id, which
    /// needs a writer-lane author sequence only the room lock can safely
    /// assign), and it is a genuinely distinct logical identity from the
    /// physical ciphertext hash the owning [`PhysicalBlobKey`] already keys
    /// by -- exactly the same relationship [`Self::Content`] already has to
    /// its own physical hash, unlike this scoped attachment's own hash,
    /// which would be redundant with the key it is an owner of.
    ScopedAttachment(ContentId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobOwner {
    pub kind: PhysicalBlobOwnerKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PhysicalBlobLeaseScope {
    Content(ContentId),
    Branding(RoomBrandingId),
    SpaceAttachment(RoomAttachmentId),
    /// ADR 0055 plan slice S23c1, owner decision 21: mirrors
    /// [`PhysicalBlobOwnerKind::ScopedAttachment`]/[`PhysicalBlobTag::ScopedAttachment`].
    ScopedAttachment(ContentId),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalBlobLeaseKind {
    Import,
    Download,
    Serve,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobLease {
    pub token: PhysicalBlobLeaseToken,
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub scope: PhysicalBlobLeaseScope,
    pub kind: PhysicalBlobLeaseKind,
    pub acquired_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobRecord {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub serve_class: Option<PhysicalBlobServeClass>,
    pub revision: u64,
    pub retain_until_ms: u64,
    pub eligible_after_ms: Option<u64>,
    pub last_used_at_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalBlobServeClass {
    Generic,
    Space,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhysicalBlobGcClaim {
    pub key: PhysicalBlobKey,
    pub exact_bytes: u64,
    pub token: PhysicalBlobGcClaimToken,
    pub record_revision: u64,
    pub claimed_at_ms: u64,
    pub expected_tags: Vec<PhysicalBlobTag>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PhysicalBlobTag {
    Content(ContentId),
    Branding(RoomBrandingId),
    SpaceAttachment(RoomAttachmentId),
    /// ADR 0055 plan slice S23b2: mirrors [`PhysicalBlobOwnerKind::ScopedAttachment`].
    ScopedAttachment(ContentId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalBlobApply {
    Inserted,
    Updated,
    Deleted,
    Duplicate,
}

#[derive(Debug, thiserror::Error)]
pub enum PhysicalBlobStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("physical blob key or size is invalid")]
    InvalidBinding,
    #[error("physical blob durable record is invalid")]
    InvalidRecord,
    #[error("physical blob local token is invalid")]
    InvalidToken,
    #[error("physical blob time is invalid or regressed")]
    InvalidTime,
    #[error("physical blob hash has conflicting exact size")]
    HashSizeConflict,
    #[error("physical blob logical owner conflicts with durable state")]
    OwnerConflict,
    #[error("physical blob lease conflicts with durable state")]
    LeaseConflict,
    #[error("physical blob collection claim conflicts with durable state")]
    ClaimConflict,
    #[error("physical blob collection tag is invalid")]
    InvalidTag,
    #[error("physical blob collection tag quota exceeded")]
    TagQuota,
    #[error("physical blob collection tag conflicts with another claim")]
    TagConflict,
    #[error("physical blob collection is not eligible")]
    GcNotEligible,
    #[error("physical blob collection claim does not match durable state")]
    ClaimMismatch,
    #[error("physical blob record is missing")]
    RecordMissing,
    #[error("physical blob owner quota exceeded")]
    OwnerQuota,
    #[error("physical blob record quota exceeded")]
    RecordQuota,
    #[error("physical blob byte quota exceeded")]
    ByteQuota,
    #[error("physical blob lease quota exceeded")]
    LeaseQuota,
    #[error("physical blob lease TTL is invalid")]
    LeaseTtl,
    #[error("physical blob list limit is invalid")]
    InvalidLimit,
    #[error("physical blob revision overflow")]
    RevisionOverflow,
}
