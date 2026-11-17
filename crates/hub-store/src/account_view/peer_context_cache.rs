//! H8: each peer's validated governance context, kept while its evidence is unchanged.
//!
//! A rebuild validates every peer's whole governance (signature checks) before it reduces
//! that peer's relationships. The context is a pure function of the peer's evidence set, so a
//! rebuild reuses the one it validated for a peer whose evidence identity did not move, and
//! re-validates only the peers whose evidence changed.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
};

use hub_core::ids::AccountId;
use hub_viewbase::{CompleteGovernance, ManifestCatalog};

/// A peer's validated governance and its manifest catalog, as the account view reduces it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedPeerContext {
    pub governance: CompleteGovernance,
    pub manifests: ManifestCatalog,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// How many peer contexts the rebuild validated instead of reusing (H8 test oracle).
    static PEER_CONTEXT_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: counts one peer context validated from its signed governance.
#[cfg(any(test, feature = "test-support"))]
pub fn record_peer_context_validation_for_test() {
    PEER_CONTEXT_VALIDATIONS.with(|count| count.set(count.get() + 1));
}

/// Test-only: how many peer contexts were validated since the last call.
#[cfg(any(test, feature = "test-support"))]
pub fn take_peer_context_validations_for_test() -> usize {
    PEER_CONTEXT_VALIDATIONS.with(|count| count.replace(0))
}

/// Per (local account, peer) the context validated for one evidence identity.
#[derive(Default)]
pub struct PeerContextCache {
    entries: Mutex<BTreeMap<(AccountId, AccountId), PeerContextEntry>>,
}

/// One peer's evidence identity and the context validated for it.
type PeerContextEntry = ([u8; 32], Arc<ValidatedPeerContext>);

impl PeerContextCache {
    /// The context kept for `key`, `None` once the peer's evidence identity moved.
    pub fn get(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: &[u8; 32],
    ) -> Option<Arc<ValidatedPeerContext>> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(local_account, peer_account))
            .filter(|(known, _)| known == key)
            .map(|(_, context)| Arc::clone(context))
    }

    /// Keeps `context` for `key`, replacing the peer's older evidence context.
    pub fn put(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        key: [u8; 32],
        context: Arc<ValidatedPeerContext>,
    ) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((local_account, peer_account), (key, context));
    }

    /// Drops every context of `local_account` whose peer the rebuild no longer reads, so a
    /// removed peer leaves no entry behind.
    pub fn retain_peers(&self, local_account: AccountId, present: &BTreeSet<AccountId>) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(owner, peer), _| *owner != local_account || present.contains(peer));
    }
}
