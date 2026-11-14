//! Which device chains found or deny each account's memberships: what a loss's reduced frontier keeps.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::ids::AccountId;

/// Which device chains found or deny each account's memberships.
#[derive(Default)]
pub(super) struct MemberChains {
    founders: BTreeMap<AccountId, BTreeSet<usize>>,
    deniers: BTreeMap<AccountId, BTreeSet<usize>>,
}

impl MemberChains {
    pub(super) fn record_founder(&mut self, account: AccountId, chain: usize) {
        self.founders.entry(account).or_default().insert(chain);
    }

    pub(super) fn record_denier(&mut self, account: AccountId, chain: usize) {
        self.deniers.entry(account).or_default().insert(chain);
    }

    pub(super) fn founders(&self, account: AccountId) -> impl Iterator<Item = usize> + '_ {
        self.founders
            .get(&account)
            .into_iter()
            .flat_map(|chains| chains.iter().copied())
    }

    pub(super) fn deniers(&self, account: AccountId) -> impl Iterator<Item = usize> + '_ {
        self.deniers
            .get(&account)
            .into_iter()
            .flat_map(|chains| chains.iter().copied())
    }
}
