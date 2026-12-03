//! In-memory hourly read budgets for public account-authority capabilities.
//! They bound repeated snapshot egress without creating a durable counter or a
//! shared store-wide wall that one code holder can fill for everyone.

use crate::{Result, StoreError};
use hub_core::mailbox::ids::GrantId;
use std::{collections::BTreeMap, sync::Mutex};

const HOUR_MS: u64 = 3_600_000;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_ENDPOINT_BYTES: u64 = 64 * 1024 * 1024;
/// bound: object -- bounds one read or exchange; nothing accumulates.
const MAX_ENTRIES: usize = 65_536;

#[derive(Default)]
struct Counts {
    hour: u64,
    grants: BTreeMap<GrantId, u64>,
    endpoints: BTreeMap<[u8; 32], u64>,
}

/// One hourly window of public authority-read egress per grant and endpoint.
#[derive(Default)]
pub(crate) struct AuthorityReadBudget(Mutex<Counts>);

impl AuthorityReadBudget {
    pub(crate) fn poisoned(&self) -> bool {
        self.0.is_poisoned()
    }

    /// Charges `bytes` to `grant` and `endpoint`; a grant may read twice its
    /// advertised snapshot budget in one hour, enough for one interrupted retry.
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
            counts.endpoints.clear();
        }
        let grant_used = counts
            .grants
            .get(&grant)
            .copied()
            .unwrap_or(0)
            .checked_add(bytes)
            .ok_or(StoreError::Full)?;
        let endpoint_used = counts
            .endpoints
            .get(endpoint)
            .copied()
            .unwrap_or(0)
            .checked_add(bytes)
            .ok_or(StoreError::Full)?;
        if grant_used > grant_limit.saturating_mul(2).max(1) || endpoint_used > MAX_ENDPOINT_BYTES {
            return Err(StoreError::RetryLater);
        }
        if counts.grants.len() < MAX_ENTRIES || counts.grants.contains_key(&grant) {
            counts.grants.insert(grant, grant_used);
        }
        if counts.endpoints.len() < MAX_ENTRIES || counts.endpoints.contains_key(endpoint) {
            counts.endpoints.insert(*endpoint, endpoint_used);
        }
        Ok(())
    }
}
