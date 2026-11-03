//! Account-scoped one-shot startup fault, absent without swarm-hooks.
use hub_core::ids::AccountId;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};
fn attempts() -> &'static Mutex<BTreeMap<AccountId, u32>> {
    static ATTEMPTS: OnceLock<Mutex<BTreeMap<AccountId, u32>>> = OnceLock::new();
    ATTEMPTS.get_or_init(Mutex::default)
}
/// Fail the next runtime start for this account, retaining an observation counter.
pub fn arm_network_start_failure(account: AccountId) {
    attempts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(account, 0);
}
/// Number of actual start attempts after arming this account.
pub fn network_start_attempts(account: AccountId) -> u32 {
    attempts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&account)
        .copied()
        .unwrap_or(0)
}
pub(crate) fn fail_network_start(account: AccountId) -> bool {
    let mut rows = attempts().lock().unwrap_or_else(|e| e.into_inner());
    let Some(count) = rows.get_mut(&account) else {
        return false;
    };
    *count += 1;
    *count == 1
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fails_once_and_never_another_account() {
        let a = AccountId::from_bytes([231; 32]);
        let b = AccountId::from_bytes([232; 32]);
        arm_network_start_failure(a);
        assert!(!fail_network_start(b));
        assert!(fail_network_start(a));
        assert!(!fail_network_start(a));
        assert_eq!(network_start_attempts(a), 2);
    }
}
