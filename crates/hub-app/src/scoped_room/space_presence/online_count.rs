use hub_core::ids::AccountId;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// One entry per online account, independent of its number of devices.
#[derive(Default)]
pub(super) struct OnlineCount {
    accounts: BTreeMap<AccountId, u64>,
    deadlines: BTreeSet<(u64, AccountId)>,
    blocked: Arc<BTreeSet<AccountId>>,
    visible: usize,
}
impl OnlineCount {
    pub(super) fn set(&mut self, account: AccountId, until: Option<u64>) {
        if self.accounts.get(&account).copied() == until {
            return;
        }
        if let Some(old) = self.accounts.remove(&account) {
            self.deadlines.remove(&(old, account));
            if !self.blocked.contains(&account) {
                self.visible -= 1;
            }
        }
        if let Some(until) = until {
            self.accounts.insert(account, until);
            self.deadlines.insert((until, account));
            if !self.blocked.contains(&account) {
                self.visible += 1;
            }
        }
    }
    pub(super) fn blocked(&mut self, blocked: Arc<BTreeSet<AccountId>>) {
        if Arc::ptr_eq(&self.blocked, &blocked) {
            return;
        }
        for account in self.blocked.symmetric_difference(&blocked) {
            if self.accounts.contains_key(account) {
                if blocked.contains(account) {
                    self.visible -= 1;
                } else {
                    self.visible += 1;
                }
            }
        }
        self.blocked = blocked;
    }
    pub(super) fn expired(&self, now: u64) -> Option<AccountId> {
        self.deadlines
            .first()
            .filter(|(until, _)| *until <= now)
            .map(|(_, account)| *account)
    }
    pub(super) fn contains(&self, account: AccountId) -> bool {
        self.accounts.contains_key(&account)
    }
    pub(super) fn len(&self) -> usize {
        self.accounts.len()
    }
    pub(super) fn visible(&self) -> usize {
        self.visible
    }
}
