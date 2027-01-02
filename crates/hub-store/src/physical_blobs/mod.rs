//! Shared durable custody for one exact physical Iroh blob.
//!
//! Logical content records stay separate. This module owns only raw hash/size
//! custody, leases, grace, and exact collection claims.

pub(crate) mod budget;
pub(crate) mod codec;
#[cfg(test)]
pub(crate) use codec::PHYSICAL_ROWS_READ;
pub(crate) mod gc;
mod model;
pub(crate) mod owner_locator_index;
mod repository;
pub(crate) mod transaction;

pub(crate) const RECORDS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_records");
pub(crate) const OWNERS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_owners");
pub(crate) const LEASES: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_leases");
/// `blob || lease token` of every lease, empty values: the leases of one blob by prefix.
/// Derived from [`LEASES`] with [`LEASE_EXPIRIES`] (`transaction::ensure_lease_index_in_write`).
pub(crate) const LEASE_BLOBS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_lease_blobs");
/// `expires at || lease token` of every lease, empty values: the expired leases by range.
pub(crate) const LEASE_EXPIRIES: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_lease_expiries");
pub(crate) const GC_CLAIMS: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_gc_claims");
/// BE-02: `eligible after || blob` of every record with a collection time, empty values.
pub(crate) const ELIGIBLE: redb::TableDefinition<&[u8], &[u8]> =
    redb::TableDefinition::new("physical_blob_eligible");

pub use model::{
    MAX_PHYSICAL_BLOB_CLAIMS_PAGE, MAX_PHYSICAL_BLOB_CUSTODY_PAGE, MAX_PHYSICAL_BLOB_GC_CANDIDATES,
    MAX_PHYSICAL_BLOB_LEASE_TTL_MS, MAX_PHYSICAL_BLOB_LEASES, MAX_PHYSICAL_BLOB_OWNERS,
    MAX_PHYSICAL_BLOB_TAGS_PER_CLAIM, MAX_PHYSICAL_BLOB_TAGS_TOTAL, PHYSICAL_BLOB_GC_GRACE_MS,
    PhysicalBlobApply, PhysicalBlobCustody, PhysicalBlobGcClaim, PhysicalBlobGcClaimToken,
    PhysicalBlobKey, PhysicalBlobLease, PhysicalBlobLeaseKind, PhysicalBlobLeaseScope,
    PhysicalBlobLeaseToken, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobRecord,
    PhysicalBlobServeClass, PhysicalBlobStoreError, PhysicalBlobTag,
};
pub use repository::{
    PhysicalBlobClaimInput, PhysicalBlobLeaseInput, PhysicalBlobOwnerRemoval,
    PhysicalBlobRepository,
};

#[cfg(test)]
mod owner_state_prefix_tests;
#[cfg(test)]
mod tests;
