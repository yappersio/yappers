//! Explicit reference-host budgets; no ceiling reserves physical storage by itself.

use hub_core::{
    codec::CanonicalBody,
    mailbox::{ids::StoreId, provisioning::Plan},
    wire::Ed25519PublicKey,
};

/// SRV-06: one allocation's whole control state at the protocol bounds: its
/// roster, 32 slot reservations and every grant decision the ledger may hold
/// (`MAX_GRANT_DECISIONS`, active and retired). The byte budget therefore
/// never binds before the count bounds do; pruning retired decisions is the
/// grant ledger's own rule (caps-mailbox L12).
///
/// bound: live -- one allocation's control state; follows its live grant decisions (L12).
pub(crate) const MAX_ALLOCATION_CONTROL_BYTES: u64 =
    (hub_core::mailbox::storage_types::slots::AllocationControlRow::MAX_BODY_BYTES as u64 + 32)
        + 32 * crate::slots::SLOT_CONTROL_RESERVATION
        + hub_core::mailbox::grants::MAX_GRANT_DECISIONS as u64
            * (hub_core::mailbox::storage_types::control_rows::StoredGrant::MAX_BODY_BYTES
                + crate::grants::GRANT_ROW_OVERHEAD) as u64;

/// A labelled sanity bound on installed allocations, never a capacity plan:
/// an empty allocation holds only a few KiB (its roster, one slot, usage and
/// standing rows, its admission binding), and the control budget refuses new
/// unestablished allocations long before this (owner direction 2026-11-29).
///
/// bound: stranger -- accounts on a mailbox; idle reclaim frees unestablished ones, and the control
/// budget refuses new ones long before it.
pub(crate) const MAX_ALLOCATIONS: u32 = 1 << 24;

/// Store identity and operating budgets supplied by the thin service adapter.
#[derive(Clone)]
pub struct StoreConfig {
    /// The mailbox mode. Empty: PUBLIC, open signup with the public
    /// defences (signup work that never drops to zero, prioritised admission
    /// under pressure, idle reclaim). Otherwise PRIVATE: only these accounts may own
    /// allocations, and the public defences are off.
    pub allowed_accounts: std::collections::BTreeSet<hub_core::ids::AccountId>,
    /// The least signup work a PUBLIC mailbox asks, in bits; more as load
    /// and fill rise. The reference profile never asks zero; only isolated
    /// tests lower it.
    pub signup_min_bits: u8,
    /// Stable configured identity, independent of transport key and incarnation.
    pub store_id: StoreId,
    /// Pinned service key validating allocation certificates and rosters.
    pub service_key: Ed25519PublicKey,
    /// Current transport key validating signed admission work offers.
    pub endpoint_key: Ed25519PublicKey,
    /// Descriptor-supported plan ceiling; a certificate is not a byte reservation.
    pub supported_plan: Plan,
    /// Combined redb cache budget in bytes, at most 512 MiB by default.
    pub cache_bytes: usize,
    /// Maximum terminal entries, counting accepted bodies' future fences too.
    pub terminal_entries: u64,
    /// Global terminal bytes including the 40-byte record and 41-byte index.
    pub terminal_bytes: u64,
    /// Combined charged recovery/authority bytes, including candidates.
    pub record_bytes: u64,
    /// Store-wide resident stranger request bytes (public and invitation
    /// pools); records plus pools never pass `record_bytes` either.
    pub request_pool_bytes: u64,
    /// Default maximum control metadata per allocation.
    pub control_bytes_per_allocation: u64,
    /// Global maximum control metadata.
    pub control_bytes: u64,
    /// Global maximum resident ordinary inbox bytes (fair-shared like the
    /// other budgets). Keep it below the disk's free space.
    pub resident_body_bytes: u64,
    /// Native filesystem free-space probe supplied by the hosting service.
    /// Without one, protected writes are refused, including sparse/COW page reuse.
    pub capacity_probe: Option<crate::capacity::CapacityProbe>,
    /// Physical bytes reserved for ordinary inbox acceptance during protected growth.
    pub inbox_reserve_bytes: u64,
    /// Physical bytes inbox body growth leaves free, so ACK, expiry and control
    /// maintenance still commit on a nearly full disk. Smaller than
    /// `inbox_reserve_bytes`: inbox bodies may use that reserve, records and control may not.
    pub body_floor_bytes: u64,
}
impl StoreConfig {
    /// Reference profile from the approved resource contract; no secrets are retained.
    pub const fn reference(
        store_id: StoreId,
        service_key: Ed25519PublicKey,
        endpoint_key: Ed25519PublicKey,
    ) -> Self {
        Self {
            allowed_accounts: std::collections::BTreeSet::new(),
            signup_min_bits: crate::work_floor::SIGNUP_MIN_BITS,
            store_id,
            service_key,
            endpoint_key,
            supported_plan: Plan {
                retention_days: 30,
                max_items: 10_000,
                max_bytes: 16 * 1024 * 1024,
                max_grants: hub_core::mailbox::grants::MAX_ACTIVE_GRANTS as u16,
                recovery_budget_bytes: 256 * 1024 * 1024,
                authority_budget_bytes: 256 * 1024 * 1024,
                authority_max_snapshots: 32,
                ext: hub_core::codec::OpaqueExtensions::empty(),
            },
            cache_bytes: 512 * 1024 * 1024,
            terminal_entries: 100_000_000,
            terminal_bytes: 8 * 1024 * 1024 * 1024,
            record_bytes: 16 * 1024 * 1024 * 1024,
            request_pool_bytes: 2 * 1024 * 1024 * 1024,
            control_bytes_per_allocation: MAX_ALLOCATION_CONTROL_BYTES,
            control_bytes: 8 * 1024 * 1024 * 1024,
            resident_body_bytes: 64 * 1024 * 1024 * 1024,
            capacity_probe: None,
            inbox_reserve_bytes: 8 * 1024 * 1024 * 1024,
            body_floor_bytes: 1024 * 1024 * 1024,
        }
    }
    /// Whether this mailbox is public (open signup with the public defences).
    pub fn is_public(&self) -> bool {
        self.allowed_accounts.is_empty()
    }

    /// Normal initial certificate profile, separately bounded by the supported ceiling.
    pub fn initial_plan(&self) -> Plan {
        Plan::DEFAULT_CERTIFICATE
    }
}
