//! Explicit reference-host budgets; no ceiling reserves physical storage by itself.

use hub_core::{
    mailbox::{ids::StoreId, provisioning::Plan},
    wire::Ed25519PublicKey,
};

/// Store identity and operating budgets supplied by the thin service adapter.
#[derive(Clone)]
pub struct StoreConfig {
    /// Accounts permitted to own allocations; empty keeps signup open.
    pub allowed_accounts: std::collections::BTreeSet<hub_core::ids::AccountId>,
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
    /// Part of record_bytes reserved for replacement/revocation candidates.
    pub replacement_reserve: u64,
    /// Default maximum control metadata per allocation.
    pub control_bytes_per_allocation: u64,
    /// Global maximum control metadata.
    pub control_bytes: u64,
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
            replacement_reserve: 1024 * 1024 * 1024,
            // Room for a full grant set (about 7 MiB at 32,768 grants)
            // beside the roster, slots and usage rows.
            control_bytes_per_allocation: 16 * 1024 * 1024,
            control_bytes: 8 * 1024 * 1024 * 1024,
            capacity_probe: None,
            inbox_reserve_bytes: 8 * 1024 * 1024 * 1024,
            body_floor_bytes: 1024 * 1024 * 1024,
        }
    }
    /// Normal initial certificate profile, separately bounded by the supported ceiling.
    pub fn initial_plan(&self) -> Plan {
        Plan::DEFAULT_CERTIFICATE
    }
}
