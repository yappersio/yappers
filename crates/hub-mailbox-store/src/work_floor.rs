//! The work a budget everyone shares asks for as it fills (MS-4). The store's
//! daily signups and a target's hourly stranger requests are free while they
//! are mostly unused; past a quarter, half and three quarters of the budget,
//! each new entry needs an offer of at least 4, 8 and 12 bits (Argon2), so
//! draining a budget costs more the closer it is to empty. The offer carries
//! its bits signed, and the store checks them again when the entry commits,
//! so an offer fetched while the budget was empty is no way around it.

use crate::{
    Result, StoreError, policy,
    quota::Scope,
    rate, request_pool, schema,
    tables::{self, ReadTables},
};
use hub_core::mailbox::{
    ids::AllocationId, storage_types::control_rows::ControlCounter, work::WorkProof,
};

/// The store-wide signups of one day (`signup/preflight.rs`).
pub(crate) const SIGNUPS_PER_DAY: u32 = 1_000;
pub(crate) const STORE_DAY_KEY: &[u8] = b"store/day";
const DAY_MS: u64 = 86_400_000;

/// The bits a budget with `used` of `limit` taken asks of the next entry.
pub(crate) fn bits(used: u32, limit: u32) -> u8 {
    if limit == 0 {
        return 12;
    }
    match u64::from(used) * 4 / u64::from(limit) {
        0 => 0,
        1 => 4,
        2 => 8,
        _ => 12,
    }
}

/// The floor for a signup now.
pub(crate) fn signup(tx: &impl ReadTables, now: u64) -> Result<u8> {
    let used = tables::get::<ControlCounter>(tx, schema::SIGNUP_COUNTS, STORE_DAY_KEY)?
        .filter(|row| row.bucket == now / DAY_MS)
        .map_or(0, |row| row.count);
    Ok(bits(used, SIGNUPS_PER_DAY))
}

/// The hourly stranger budget of `allocation` with `per_hour` allowed.
pub(crate) fn public_limit(per_hour: u16) -> rate::Limit {
    rate::Limit {
        category: 3,
        window_ms: 3_600_000,
        items: u32::from(per_hour),
        bytes: u64::MAX,
    }
}

/// The floor for a stranger request to `allocation` with `per_hour` allowed.
pub(crate) fn request(
    tx: &impl ReadTables,
    allocation: AllocationId,
    per_hour: u16,
    now: u64,
) -> Result<u8> {
    let limit = public_limit(per_hour);
    let items = limit.items;
    Ok(bits(
        rate::used(tx, Scope::Public(allocation), limit, now)?,
        items,
    ))
}

/// The floor for a stranger request to the entry `entry_id`; 0 for an entry
/// that names no open request policy (the request is refused later anyway).
pub(crate) fn request_entry(tx: &impl ReadTables, entry_id: [u8; 16], now: u64) -> Result<u8> {
    let Some(owner) = tables::raw_get(tx, schema::REQUEST_INDEX, &entry_id)? else {
        return Ok(0);
    };
    let allocation = AllocationId::from_bytes(
        owner
            .as_slice()
            .try_into()
            .map_err(|_| StoreError::Integrity)?,
    );
    let Some(policy) = request_pool::current_policy(tx, allocation)? else {
        return Ok(0);
    };
    request(
        tx,
        allocation,
        policy
            .stranger_per_hour
            .min(policy::PUBLIC_REQUESTS_PER_HOUR),
        now,
    )
}

/// Refuses `proof` when it is missing or asks for less than `floor` bits.
pub(crate) fn check(proof: Option<&WorkProof>, floor: u8) -> Result<()> {
    if floor == 0 {
        return Ok(());
    }
    let bits = proof
        .map(|proof| proof.offer.decode().map(|offer| offer.bits))
        .transpose()?;
    if bits.is_some_and(|bits| bits >= floor) {
        Ok(())
    } else {
        Err(StoreError::WorkRequired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_asks_more_work_as_it_fills() {
        assert_eq!(bits(0, 1_000), 0);
        assert_eq!(bits(249, 1_000), 0);
        assert_eq!(bits(250, 1_000), 4);
        assert_eq!(bits(500, 1_000), 8);
        assert_eq!(bits(750, 1_000), 12);
        assert_eq!(bits(999, 1_000), 12);
        assert_eq!(bits(0, 0), 12);
        assert!(check(None, 0).is_ok());
        assert!(matches!(check(None, 4), Err(StoreError::WorkRequired)));
    }
}
