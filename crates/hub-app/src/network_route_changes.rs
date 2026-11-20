//! Native route hints retain precise changed peers across coalesced UI wakes.

use hub_core::{account_view::AccountViewCheckpoint, ids::AccountId};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};

const MAX_DIRTY_PEERS: usize = 512;

#[derive(Default)]
struct Changes {
    projection: Option<Arc<AccountViewCheckpoint>>,
    /// The full validated view of the last whole publication, while it is the projection.
    validated: Option<Arc<ValidatedAccountViewCheckpoint>>,
    receipt: Option<hub_store::PublishedAccountViewReceipt>,
    pending: BTreeSet<AccountId>,
    queue: VecDeque<AccountId>,
    epoch: u64,
    peer_epochs: BTreeMap<AccountId, u64>,
    unknown: bool,
    removal_targets: BTreeSet<AccountId>,
    /// A route was admitted from the account authority record after the running plan was
    /// built: only a full plan learns it.
    full_reconcile: bool,
}

#[derive(Default)]
pub(crate) struct NetworkRouteChanges(Mutex<BTreeMap<AccountId, Changes>>);

impl NetworkRouteChanges {
    pub(crate) fn peer(&self, local: AccountId, peer: AccountId) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.entry(local).or_default();
        changes.epoch = changes.epoch.wrapping_add(1);
        if changes.peer_epochs.len() < MAX_DIRTY_PEERS * 8
            || changes.peer_epochs.contains_key(&peer)
        {
            changes.peer_epochs.insert(peer, changes.epoch);
        } else {
            changes.unknown = true;
        }
        if changes.pending.contains(&peer) {
            return;
        }
        if changes.pending.len() == MAX_DIRTY_PEERS {
            changes.unknown = true;
            return;
        }
        changes.pending.insert(peer);
        changes.queue.push_back(peer);
    }

    pub(crate) fn unknown(&self, local: AccountId) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.entry(local).or_default();
        changes.unknown = true;
    }

    pub(crate) fn request_full_reconcile(&self, local: AccountId) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        accounts.entry(local).or_default().full_reconcile = true;
    }

    pub(crate) fn full_reconcile_pending(&self, local: AccountId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&local)
            .is_some_and(|changes| changes.full_reconcile)
    }

    pub(crate) fn clear_full_reconcile(&self, local: AccountId) {
        if let Some(changes) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&local)
        {
            changes.full_reconcile = false;
        }
    }

    pub(crate) fn remember(
        &self,
        projection: Arc<ValidatedAccountViewCheckpoint>,
        receipt: hub_store::PublishedAccountViewReceipt,
    ) {
        if !receipt.matches(&projection) {
            return;
        }
        let local = projection.checkpoint().account_id;
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.entry(local).or_default();
        if changes
            .receipt
            .as_ref()
            .is_some_and(|old| old.generation() > receipt.generation())
        {
            return;
        }
        changes.projection = Some(Arc::new(projection.checkpoint().clone()));
        changes.validated = Some(projection);
        changes.receipt = Some(receipt);
    }

    pub(crate) fn projection(&self, local: AccountId) -> Option<Arc<AccountViewCheckpoint>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&local)
            .and_then(|changes| changes.projection.clone())
    }

    pub(crate) fn published(
        &self,
        local: AccountId,
    ) -> Option<(
        Arc<ValidatedAccountViewCheckpoint>,
        hub_store::PublishedAccountViewReceipt,
    )> {
        let accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.get(&local)?;
        Some((changes.validated.clone()?, changes.receipt.clone()?))
    }

    pub(crate) fn drain(&self, local: AccountId, budget: usize) -> (Vec<AccountId>, bool, u64) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.entry(local).or_default();
        let mut peers = Vec::new();
        while peers.len() < budget {
            let Some(peer) = changes.queue.pop_front() else {
                break;
            };
            changes.pending.remove(&peer);
            peers.push(peer);
        }
        let unknown = std::mem::take(&mut changes.unknown);
        (peers, unknown, changes.epoch)
    }

    pub(crate) fn peer_epoch(&self, local: AccountId, peer: AccountId) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&local)
            .map_or(0, |changes| {
                changes
                    .peer_epochs
                    .get(&peer)
                    .copied()
                    .unwrap_or(changes.epoch)
            })
    }

    pub(crate) fn removal_target(&self, local: AccountId, peer: AccountId, pending: bool) {
        let mut accounts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changes = accounts.entry(local).or_default();
        if pending {
            changes.removal_targets.insert(peer);
        } else {
            changes.removal_targets.remove(&peer);
        }
    }

    pub(crate) fn owns_removal(&self, local: AccountId, peer: AccountId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&local)
            .is_some_and(|changes| changes.removal_targets.contains(&peer))
    }
    pub(crate) fn has_pending(&self, local: AccountId) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&local)
            .is_some_and(|changes| !changes.pending.is_empty())
    }

    /// A plan that has just built every route from the current view has no peer left for a
    /// full audit to discover; the change that raised the flag is already in those routes.
    pub(crate) fn clear_unknown(&self, local: AccountId) {
        if let Some(changes) = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&local)
        {
            changes.unknown = false;
        }
    }
}

impl crate::HubApp {
    pub(crate) fn notify_network_route_peer_changed(&self, local: AccountId, peer: AccountId) {
        self.network_route_changes.peer(local, peer);
        let _ = self
            .state_invalidations
            .publish(local, [crate::StateInvalidationScope::NetworkRoutes]);
    }

    pub(crate) fn notify_peer_account_state_changed(&self, local: AccountId, peer: AccountId) {
        self.network_route_changes.peer(local, peer);
        self.friend_resync_peer_changed(local, peer);
        self.scoped_room_runtime.blocks().invalidate();
        let _ = self.state_invalidations.publish(
            local,
            [
                crate::StateInvalidationScope::AccountProjection,
                crate::StateInvalidationScope::NetworkRoutes,
            ],
        );
    }

    /// The supplied checkpoint has already passed its durable publication transaction.
    pub(crate) fn remember_network_route_projection(
        &self,
        projection: Arc<ValidatedAccountViewCheckpoint>,
        receipt: hub_store::PublishedAccountViewReceipt,
    ) {
        self.network_route_changes.remember(projection, receipt);
    }
}
