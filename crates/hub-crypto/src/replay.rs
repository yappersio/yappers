//! A process-local replay cache for root-signed restore requests. The signed
//! freshness window bounds how long an entry is kept. Each signed request is
//! consumed once at a serving boundary, keyed by its root signature: the exact
//! signed bytes are never served twice, while the restoring device's fresh
//! requests of one restore (retries, pages, the next friend) each pass.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock, PoisonError},
};

use hub_core::ids::AccountId;

/// Seen requests: the owner and the request's root signature, with when the entry expires.
type Seen = HashMap<(AccountId, [u8; 64]), u64>;

fn seen() -> &'static Mutex<Seen> {
    static SEEN: OnceLock<Mutex<Seen>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Consumes the signed request of `account` whose root signature is `signature`, as of
/// `now_ms`; `false` when the same signed request was already served inside `keep_ms`.
/// Entries are dropped once their window has passed.
pub fn consume_signed_request(
    account: AccountId,
    signature: [u8; 64],
    now_ms: u64,
    keep_ms: u64,
) -> bool {
    let mut seen = seen().lock().unwrap_or_else(PoisonError::into_inner);
    seen.retain(|_, expires| *expires > now_ms);
    let key = (account, signature);
    if seen.contains_key(&key) {
        return false;
    }
    seen.insert(key, now_ms.saturating_add(keep_ms));
    true
}
