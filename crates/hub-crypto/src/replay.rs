//! A process-local replay cache for root-signed restore requests. The signed
//! freshness window bounds how long an entry is kept; a nonce is consumed once
//! at a serving boundary.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock, PoisonError},
};

use hub_core::ids::AccountId;

fn seen() -> &'static Mutex<HashMap<(AccountId, [u8; 32]), u64>> {
    static SEEN: OnceLock<Mutex<HashMap<(AccountId, [u8; 32]), u64>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Consumes `nonce` for `account` as of `now_ms`; `false` when it was already
/// used inside `keep_ms`. Entries are dropped once their window has passed.
pub fn consume_signed_nonce(
    account: AccountId,
    nonce: [u8; 32],
    now_ms: u64,
    keep_ms: u64,
) -> bool {
    let mut seen = seen().lock().unwrap_or_else(PoisonError::into_inner);
    seen.retain(|_, expires| *expires > now_ms);
    let key = (account, nonce);
    if seen.contains_key(&key) {
        return false;
    }
    seen.insert(key, now_ms.saturating_add(keep_ms));
    true
}
