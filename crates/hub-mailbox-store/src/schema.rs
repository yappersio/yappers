//! One physical table registry; ordered integer keys are fixed big endian.

use hub_core::mailbox::{
    grants::GrantKind,
    ids::{AllocationId, CopyId, GrantId, SlotId},
    records::RecordKind,
};
use redb::TableDefinition;

pub(crate) type BytesTable = TableDefinition<'static, &'static [u8], &'static [u8]>;
pub(crate) const META: BytesTable = TableDefinition::new("mailbox.meta");
pub(crate) const CERTIFICATES: BytesTable = TableDefinition::new("mailbox.certificates");
pub(crate) const ADMISSION_LEDGER: BytesTable = TableDefinition::new("mailbox.admission_ledger");
pub(crate) const SIGNUP_COUNTS: BytesTable = TableDefinition::new("mailbox.signup_counts");
pub(crate) const ACCOUNT_ALLOCATIONS: BytesTable =
    TableDefinition::new("mailbox.account_allocations");
pub(crate) const ALLOCATIONS: BytesTable = TableDefinition::new("mailbox.allocations");
pub(crate) const ALLOCATION_USAGE: BytesTable = TableDefinition::new("mailbox.allocation_usage");
pub(crate) const SLOTS: BytesTable = TableDefinition::new("mailbox.slots");
pub(crate) const SLOT_COUNTS: BytesTable = TableDefinition::new("mailbox.slot_counts");
pub(crate) const ACTIVATIONS: BytesTable = TableDefinition::new("mailbox.activations");
pub(crate) const REMOVED_SLOTS: BytesTable = TableDefinition::new("mailbox.removed_slots");
pub(crate) const GRANTS: BytesTable = TableDefinition::new("mailbox.grants");
pub(crate) const GRANT_ORDER: BytesTable = TableDefinition::new("mailbox.grant_order");
pub(crate) const COPY_BODIES: BytesTable = TableDefinition::new("mailbox.copy_bodies");
pub(crate) const COPY_META: BytesTable = TableDefinition::new("mailbox.copy_meta");
pub(crate) const ORDER: BytesTable = TableDefinition::new("mailbox.order");
pub(crate) const EXPIRY: BytesTable = TableDefinition::new("mailbox.expiry");
pub(crate) const EVICTABLE: BytesTable = TableDefinition::new("mailbox.evictable");
pub(crate) const TOMBSTONES: BytesTable = TableDefinition::new("mailbox.tombstones");
pub(crate) const USAGE: BytesTable = TableDefinition::new("mailbox.usage");
pub(crate) const RATES: BytesTable = TableDefinition::new("mailbox.rates");
pub(crate) const REQUEST_INDEX: BytesTable = TableDefinition::new("mailbox.request_index");
pub(crate) const SPENT_WORK: BytesTable = TableDefinition::new("mailbox.spent_work");
pub(crate) const PENDING_WAKES: BytesTable = TableDefinition::new("mailbox.pending_wakes");
pub(crate) const MAINTENANCE: BytesTable = TableDefinition::new("mailbox.maintenance");
pub(crate) const RECORD_POINTERS: BytesTable = TableDefinition::new("mailbox.record_pointers");
pub(crate) const RECORD_CANDIDATES: BytesTable = TableDefinition::new("mailbox.record_candidates");
pub(crate) const RECORD_HEADS: BytesTable = TableDefinition::new("mailbox.record_heads");
pub(crate) const RECORD_PAGES: BytesTable = TableDefinition::new("mailbox.record_pages");
pub(crate) const RECORD_GC: BytesTable = TableDefinition::new("mailbox.record_gc");
pub(crate) const RECORD_RETIRED: BytesTable = TableDefinition::new("mailbox.record_retired");
/// One standing row per installed allocation (`standing.rs`).
pub(crate) const STANDING: BytesTable = TableDefinition::new("mailbox.standing");
/// Rows maintenance could not process, moved aside verbatim (`quarantine.rs`).
pub(crate) const QUARANTINE: BytesTable = TableDefinition::new("mailbox.quarantine");

pub(crate) const LEDGER_TABLES: &[BytesTable] = &[
    META,
    CERTIFICATES,
    ADMISSION_LEDGER,
    SIGNUP_COUNTS,
    ACCOUNT_ALLOCATIONS,
    SPENT_WORK,
];
pub(crate) const MESSAGE_TABLES: &[BytesTable] = &[
    META,
    ALLOCATIONS,
    ALLOCATION_USAGE,
    SLOTS,
    SLOT_COUNTS,
    ACTIVATIONS,
    REMOVED_SLOTS,
    GRANTS,
    GRANT_ORDER,
    COPY_BODIES,
    COPY_META,
    ORDER,
    EXPIRY,
    EVICTABLE,
    TOMBSTONES,
    USAGE,
    RATES,
    REQUEST_INDEX,
    SPENT_WORK,
    PENDING_WAKES,
    MAINTENANCE,
    RECORD_POINTERS,
    RECORD_CANDIDATES,
    RECORD_HEADS,
    RECORD_PAGES,
    RECORD_GC,
    RECORD_RETIRED,
    QUARANTINE,
    STANDING,
];

pub(crate) fn slot_key(allocation: AllocationId, slot: SlotId) -> [u8; 48] {
    let mut key = [0; 48];
    for (to, from) in key
        .iter_mut()
        .zip(allocation.as_bytes().iter().chain(slot.as_bytes()))
    {
        *to = *from;
    }
    key
}
pub(crate) fn grant_key(kind: GrantKind, id: GrantId) -> [u8; 18] {
    let mut key = [0; 18];
    for (to, from) in key
        .iter_mut()
        .zip(kind.code().to_be_bytes().into_iter().chain(id.into_bytes()))
    {
        *to = from;
    }
    key
}
pub(crate) fn grant_order_key(allocation: AllocationId, kind: GrantKind, id: GrantId) -> Vec<u8> {
    [
        allocation.as_bytes().as_slice(),
        grant_key(kind, id).as_slice(),
    ]
    .concat()
}
pub(crate) fn order_key(allocation: AllocationId, sequence: u64) -> Vec<u8> {
    [allocation.as_bytes().as_slice(), &sequence.to_be_bytes()].concat()
}
pub(crate) fn expiry_key(deadline: u64, id: CopyId, tag: u8) -> Vec<u8> {
    [&deadline.to_be_bytes(), id.as_bytes().as_slice(), &[tag]].concat()
}
pub(crate) fn record_prefix(allocation: AllocationId, kind: RecordKind) -> Vec<u8> {
    [allocation.as_bytes().as_slice(), &kind.code().to_be_bytes()].concat()
}
pub(crate) fn record_key(allocation: AllocationId, kind: RecordKind, id: &[u8; 32]) -> Vec<u8> {
    [record_prefix(allocation, kind).as_slice(), id.as_slice()].concat()
}
pub(crate) fn page_key(
    allocation: AllocationId,
    kind: RecordKind,
    id: &[u8; 32],
    index: u32,
) -> Vec<u8> {
    [
        record_key(allocation, kind, id).as_slice(),
        &index.to_be_bytes(),
    ]
    .concat()
}

// These positive writes grow record/control custody, not the established inbox reserve.
pub(crate) const PROTECTED_TABLES: &[BytesTable] = &[
    ACCOUNT_ALLOCATIONS,
    CERTIFICATES,
    ADMISSION_LEDGER,
    ALLOCATIONS,
    ACTIVATIONS,
    GRANTS,
    RECORD_PAGES,
];
