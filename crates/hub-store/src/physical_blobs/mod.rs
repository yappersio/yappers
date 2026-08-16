//! Shared durable custody for one exact physical Iroh blob.
//!
//! Logical content and room-branding records stay separate. This module owns
//! only raw hash/size custody, leases, grace, and exact collection claims.

mod codec;
pub(crate) mod gc;
mod model;
mod repository;
pub(crate) mod transaction;

pub(crate) const RECORDS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_records");
pub(crate) const OWNERS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_owners");
pub(crate) const LEASES: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_leases");
pub(crate) const GC_CLAIMS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_gc_claims");

pub use model::{
    MAX_PHYSICAL_BLOB_BYTES_TOTAL, MAX_PHYSICAL_BLOB_GC_CANDIDATES, MAX_PHYSICAL_BLOB_LEASE_TTL_MS,
    MAX_PHYSICAL_BLOB_LEASES, MAX_PHYSICAL_BLOB_LEASES_PER_BLOB, MAX_PHYSICAL_BLOB_OWNERS,
    MAX_PHYSICAL_BLOB_RECORDS, MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, MAX_PHYSICAL_BLOB_TAGS_TOTAL,
    PHYSICAL_BLOB_GC_GRACE_MS, PhysicalBlobApply, PhysicalBlobGcClaim, PhysicalBlobGcClaimToken,
    PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
    PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobRecord,
    PhysicalBlobServeClass, PhysicalBlobStoreError, PhysicalBlobTag, SpaceAttachmentPreparationId,
};
pub use repository::{PhysicalBlobClaimInput, PhysicalBlobLeaseInput, PhysicalBlobRepository};

#[cfg(test)]
mod tests;
