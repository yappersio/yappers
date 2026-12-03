//! M19 3.1: each relationship pair's reduced view, kept while the inputs it was reduced from
//! are unchanged.
//!
//! A pair's view is a pure function of the pair's document revision, the local and peer
//! authority it was reduced under, the account's private policies for the peer and the
//! locally dropped request. The caller keys each entry by a digest of exactly those inputs, so
//! a stale entry is never used: any moved input is a miss and the pair is reduced again. Every
//! entry can be thrown away and rebuilt from the stored evidence; a reduction from scratch
//! gives the same view. One entry per pair, replaced in place (latest state).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::ids::AccountId;
use hub_viewbase::{AccountRelationshipView, RelationshipRequestReduction};

/// Per (local account, peer) the view reduced for one input identity.
#[derive(Default)]
pub struct PairViewCache {
    entries: Mutex<BTreeMap<(AccountId, AccountId), PairViewEntry>>,
}

/// One pair's input identity and the view reduced from it.
type PairViewEntry = ([u8; 32], Arc<AccountRelationshipView>);

impl PairViewCache {
    /// The view kept for `key`, `None` once any input of the pair moved.
    pub fn get(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: &[u8; 32],
    ) -> Option<Arc<AccountRelationshipView>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(local_account, peer_account))
            .filter(|(known, _)| known == key)
            .map(|(_, view)| Arc::clone(view))
    }

    /// Keeps `view` for `key`, replacing the pair's older entry.
    pub fn put(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: [u8; 32],
        view: Arc<AccountRelationshipView>,
    ) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((local_account, peer_account), (key, view));
    }

    /// Drops every view of `local_account` whose pair is no longer reserved, so a removed pair
    /// leaves no entry behind.
    pub fn retain_peers(&self, local_account: AccountId, present: &BTreeSet<AccountId>) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(owner, peer), _| *owner != local_account || present.contains(peer));
    }
}

/// One pair's request verdicts by the identity of everything each verdict read.
pub type RequestVerdicts = BTreeMap<[u8; 32], RelationshipRequestReduction>;

/// M19 3.3: per (local account, peer) the request verdicts of the pair's last reduction. A
/// verdict is keyed by the request, the authority of its author and the freeze openings it was
/// checked against, so the next reduction of the pair computes only the requests whose inputs
/// moved. Each reduction replaces the pair's set (latest state): no request the pair no longer
/// holds keeps an entry.
#[derive(Default)]
pub struct RequestVerdictCache {
    entries: Mutex<BTreeMap<(AccountId, AccountId), Arc<RequestVerdicts>>>,
}

impl RequestVerdictCache {
    /// The verdicts the pair's last reduction kept; empty when none.
    pub fn get(&self, local_account: AccountId, peer_account: AccountId) -> Arc<RequestVerdicts> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(local_account, peer_account))
            .cloned()
            .unwrap_or_default()
    }

    /// Replaces the pair's verdicts with those of its latest reduction.
    pub fn put(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        verdicts: RequestVerdicts,
    ) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((local_account, peer_account), Arc::new(verdicts));
    }

    /// Drops the verdicts of `local_account`'s pairs outside `present`.
    pub fn retain_peers(&self, local_account: AccountId, present: &BTreeSet<AccountId>) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(owner, peer), _| *owner != local_account || present.contains(peer));
    }
}
