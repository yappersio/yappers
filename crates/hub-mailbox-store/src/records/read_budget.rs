//! In-memory hourly read budgets for public account-authority capabilities.
//! They bound repeated snapshot egress without creating a durable counter or a
//! shared wall that one code holder can fill for everyone (MBX-07): every
//! reader of a code has its own share of the grant, and the grant-wide total is
//! only a far larger safety net under which a reader's first snapshot is still
//! served.

use crate::{Result, StoreError};
use hub_core::mailbox::ids::GrantId;
use std::{collections::BTreeMap, sync::Mutex};

const HOUR_MS: u64 = 3_600_000;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_ENDPOINT_BYTES: u64 = 64 * 1024 * 1024;
/// bound: object -- bounds one read or exchange; nothing accumulates.
const MAX_ENTRIES: usize = 65_536;
/// What one reader may read of one grant in an hour, in snapshots: one interrupted retry.
const READER_SNAPSHOTS: u64 = 2;
/// The grant-wide safety net, in snapshots: past it only a reader's first snapshot is served.
const GRANT_SNAPSHOTS: u64 = 64;

#[derive(Default)]
struct Counts {
    hour: u64,
    grants: BTreeMap<GrantId, u64>,
    readers: BTreeMap<(GrantId, [u8; 32]), u64>,
    endpoints: BTreeMap<[u8; 32], u64>,
}

/// One hourly window of public authority-read egress per (grant, reader), grant and endpoint.
#[derive(Default)]
pub(crate) struct AuthorityReadBudget(Mutex<Counts>);

impl AuthorityReadBudget {
    pub(crate) fn poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    /// Charges `bytes` to `grant` read by `endpoint`. Each reader of a grant may read twice
    /// its advertised snapshot budget in one hour, enough for one interrupted retry; once
    /// every reader together read [`GRANT_SNAPSHOTS`] snapshots of it, a reader is still
    /// served its first full snapshot, never a repeat.
    pub(crate) fn charge(
        &self,
        grant: GrantId,
        endpoint: &[u8; 32],
        bytes: u64,
        grant_limit: u64,
        now: u64,
    ) -> Result<()> {
        let hour = now / HOUR_MS;
        let mut counts = self.0.lock().map_err(|_| StoreError::Poisoned)?;
        if counts.hour != hour {
            counts.hour = hour;
            counts.grants.clear();
            counts.readers.clear();
            counts.endpoints.clear();
        }
        let snapshot = grant_limit.max(1);
        let used = |value: Option<&u64>| {
            value
                .copied()
                .unwrap_or(0)
                .checked_add(bytes)
                .ok_or(StoreError::Full)
        };
        let grant_used = used(counts.grants.get(&grant))?;
        let reader = (grant, *endpoint);
        let reader_used = used(counts.readers.get(&reader))?;
        let endpoint_used = used(counts.endpoints.get(endpoint))?;
        let reader_limit = if grant_used > snapshot.saturating_mul(GRANT_SNAPSHOTS) {
            snapshot
        } else {
            snapshot.saturating_mul(READER_SNAPSHOTS)
        };
        if reader_used > reader_limit || endpoint_used > MAX_ENDPOINT_BYTES {
            return Err(StoreError::RetryLater);
        }
        if counts.grants.len() < MAX_ENTRIES || counts.grants.contains_key(&grant) {
            counts.grants.insert(grant, grant_used);
        }
        if counts.readers.len() < MAX_ENTRIES || counts.readers.contains_key(&reader) {
            counts.readers.insert(reader, reader_used);
        }
        if counts.endpoints.len() < MAX_ENTRIES || counts.endpoints.contains_key(endpoint) {
            counts.endpoints.insert(*endpoint, endpoint_used);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const LIMIT: u64 = 8 * 1024 * 1024; // Plan::DEFAULT_CERTIFICATE.authority_budget_bytes
    const PAGE: u64 = 262_000;

    fn endpoint(n: u32) -> [u8; 32] {
        let mut id = [0xa0; 32];
        id[..4].copy_from_slice(&n.to_be_bytes());
        id
    }

    /// MBX-07: one holder of a user's code used to spend the grant's whole hour.
    #[test]
    fn one_code_holder_cannot_spend_the_hour_for_every_other_reader() {
        let budget = AuthorityReadBudget::default();
        let grant = GrantId::from_bytes([1; 16]);
        let mut reads = 0;
        while budget.charge(grant, &endpoint(1), PAGE, LIMIT, 0).is_ok() {
            reads += 1;
            assert!(reads <= 1_000);
        }
        assert!(reads <= 65, "one reader gets about twice the snapshot");
        assert!(
            budget.charge(grant, &endpoint(2), PAGE, LIMIT, 1).is_ok(),
            "another reader of the same code is still served this hour"
        );
    }

    /// Past the grant-wide safety net, repeat reads stop, but a reader's first
    /// full snapshot is still served.
    #[test]
    fn past_the_grant_ceiling_only_first_snapshots_are_served() {
        let budget = AuthorityReadBudget::default();
        let grant = GrantId::from_bytes([2; 16]);
        let mut n = 0;
        // Many readers, each reading its full two snapshots, fill the ceiling.
        loop {
            n += 1;
            let mut refused = false;
            for _ in 0..(2 * LIMIT / PAGE) {
                if budget.charge(grant, &endpoint(n), PAGE, LIMIT, 0).is_err() {
                    refused = true;
                    break;
                }
            }
            if refused {
                break;
            }
            assert!(n < 1_000, "the grant-wide ceiling never applied");
        }
        // A repeat read of a reader that already had its first snapshot is refused ...
        assert!(budget.charge(grant, &endpoint(1), PAGE, LIMIT, 0).is_err());
        // ... and a new reader still gets its first full snapshot.
        let fresh = endpoint(5_000);
        for _ in 0..(LIMIT / PAGE) {
            assert!(budget.charge(grant, &fresh, PAGE, LIMIT, 0).is_ok());
        }
    }
}
