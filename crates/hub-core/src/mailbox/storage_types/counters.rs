//! Mutable charged-resource totals, separate from immutable signed control bytes.

use super::super::mailbox_body;

mailbox_body! {
    /// Global logical reservations; physical file headroom is checked separately.
    GlobalUsage, max=181, ext=64, {
        /// Accepted live or terminal identities whose replay fences are reserved.
        terminal_entries:u64,
        /// Bytes reserved for terminal records and expiry indexes.
        terminal_bytes:u64,
        /// Current/candidate/retired charged recovery and authority bytes.
        record_bytes:u64,
        /// Current and retired control metadata bytes.
        control_bytes:u64,
        /// Current resident copy charge, maintained on every add/release.
        resident_body_bytes:u64,
        /// Allocations with installed message-store control.
        allocations:u32,
        /// Allocations with any charged record bytes; empty allocations never
        /// dilute the record fair share.
        record_allocations:u32,
        /// Control bytes held above the per-allocation floors (fair share).
        control_excess:u64,
        /// Allocations holding control bytes above their floor.
        control_holders:u32,
        /// Record bytes held above the per-allocation floors (fair share).
        record_excess:u64,
        /// Allocations holding record bytes above their floor.
        record_holders:u32,
        /// Replay fences held above the per-allocation floors (fair share).
        terminal_excess:u64,
        /// Allocations holding replay fences above their floor.
        terminal_holders:u32,
        /// Ordinary inbox bytes held above the per-allocation floors (fair share).
        body_excess:u64,
        /// Allocations holding inbox bytes above their floor.
        body_holders:u32,
    }
}

impl GlobalUsage {
    /// Initial zero counters for a genuinely empty current message image.
    pub fn empty() -> Self {
        Self {
            terminal_entries: 0,
            terminal_bytes: 0,
            record_bytes: 0,
            control_bytes: 0,
            resident_body_bytes: 0,
            allocations: 0,
            record_allocations: 0,
            control_excess: 0,
            control_holders: 0,
            record_excess: 0,
            record_holders: 0,
            terminal_excess: 0,
            terminal_holders: 0,
            body_excess: 0,
            body_holders: 0,
            ext: Default::default(),
        }
    }
}

mailbox_body! {
    /// One allocation's mutable usage, with ordinary and request pools separate.
    AllocationUsage, max=141, ext=64, {
        /// Ordinary/own-history resident body count.
        resident_items:u32,
        /// Ordinary/own-history charged resident bytes.
        resident_bytes:u64,
        /// Next sequence for this allocation's single inbox.
        next_sequence:u64,
        /// Current and retired control metadata bytes.
        control_bytes:u64,
        /// Charged current/candidate/retired record bytes.
        record_bytes:u64,
        /// Currently assembling record candidates.
        record_candidates:u16,
        /// Current and retained authority snapshot count.
        authority_snapshots:u16,
        /// Public-stranger pool bodies.
        request_public_items:u16,
        /// Invitation-pool bodies.
        request_invitation_items:u16,
        /// Combined charged request bytes.
        request_bytes:u64,
        /// Replay fences this allocation's accepted copies hold (live or
        /// terminal), released when each fence expires.
        terminal_entries:u64,
    }
}
impl AllocationUsage {
    /// Zero charges and sequence one for an admitted empty allocation.
    pub fn empty() -> Self {
        Self {
            resident_items: 0,
            resident_bytes: 0,
            next_sequence: 1,
            control_bytes: 0,
            record_bytes: 0,
            record_candidates: 0,
            authority_snapshots: 0,
            request_public_items: 0,
            request_invitation_items: 0,
            request_bytes: 0,
            terminal_entries: 0,
            ext: Default::default(),
        }
    }
}
