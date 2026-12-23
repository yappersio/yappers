//! Event-driven point route planning; fallback audits and removal scans have explicit bounds.
use super::*;
use hub_core::{codec::encode_canonical_body, ids::DeliveryId};

const POINT_BUDGET: usize = 8;
/// An unresolved contact is tried again after 2 s, doubling with each attempt
/// in a row that stays unresolved, up to 5 min; a change to the peer starts
/// over.
const UNRESOLVED_RETRY_FIRST_MS: u64 = 2_000;
const UNRESOLVED_RETRY_MAX_MS: u64 = 300_000;
/// Most relationship heads an ended pair retires with (as `retire_ended`).
const MAX_RETIREMENT_HEADS: usize = 32;
/// How long an ended pair whose retirement failed waits for the next try.
const RETIREMENT_RETRY_MS: u64 = 300_000;

#[derive(Default)]
struct RemovalScan {
    after: Option<hub_store::PendingRouteCursor>,
    found: Option<DeliveryId>,
}

struct PeerState {
    input_hash: [u8; 32],
    route: Option<DeliveryRetryRoute>,
}

#[derive(Default)]
pub(super) struct RouteReconcileBook {
    known: BTreeSet<AccountId>,
    states: BTreeMap<AccountId, PeerState>,
    endpoints: BTreeMap<AccountId, BTreeSet<IrohEndpointId>>,
    endpoint_refs: BTreeMap<IrohEndpointId, usize>,
    reports: BTreeMap<AccountId, AccountNetworkRouteReport>,
    removal_scans: BTreeMap<AccountId, RemovalScan>,
    deadlines: BTreeSet<(u64, AccountId)>,
    peer_deadline: BTreeMap<AccountId, u64>,
    /// The next retry wait of each peer whose route stays unresolved.
    unresolved_backoff: BTreeMap<AccountId, u64>,
    /// Ended peers whose retirement was tried and settled; tried again only
    /// once the peer changes.
    retirement_settled: BTreeSet<AccountId>,
    audit_after: Option<AccountId>,
    audit_active: bool,
    audit_again: bool,
    wake: Option<tokio::task::JoinHandle<()>>,
    local_manifest: Option<ManifestId>,
    #[cfg(test)]
    before_install: Option<(
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Receiver<()>,
    )>,
    #[cfg(test)]
    work: RouteWork,
    /// Replaces the wall clock of a pass.
    #[cfg(test)]
    clock: Option<u64>,
}

#[cfg(test)]
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct RouteWork {
    contacts: usize,
    cards: usize,
    builds: usize,
    checkpoint_bytes: usize,
    removal_rows: usize,
    retirements: usize,
}

impl Drop for RouteReconcileBook {
    fn drop(&mut self) {
        if let Some(wake) = self.wake.take() {
            wake.abort();
        }
    }
}

impl RouteReconcileBook {
    fn scan_removal(
        &mut self,
        app: &HubApp,
        device: &DeviceKeyBundle,
        projection: &hub_viewbase::ValidatedAccountViewCheckpoint,
        peer: AccountId,
        now: u64,
    ) -> Result<Option<Option<DeliveryId>>, AccountNetworkRuntimeError> {
        let local = projection.checkpoint().account_id;
        let scan = self.removal_scans.entry(peer).or_default();
        let (page, next) = app
            .store()
            .outbox()
            .pending_route_page(local, peer, scan.after, 100)
            .map_err(crate::DeliveryRetryError::from)
            .map_err(DeliveryRetryRuntimeError::from)?;
        #[cfg(test)]
        {
            self.work.removal_rows += page.len();
        }
        for delivery in page {
            if crate::queued_friend_control::is_owned_pending_removal_with_projection(
                app,
                device,
                local,
                &delivery,
                Some(projection.checkpoint()),
            )
            .map_err(|error| {
                DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::OwnedControlSource(
                    Box::new(error),
                ))
            })? {
                scan.found.get_or_insert(delivery.envelope.delivery_id);
            }
        }
        scan.after = next;
        if next.is_some() {
            self.deadline(peer, now);
            return Ok(None);
        }
        let found = scan.found;
        self.removal_scans.remove(&peer);
        Ok(Some(found))
    }
    pub(super) fn seed(app: &HubApp, local: AccountId, routes: &mut AccountNetworkRoutes) -> Self {
        // The routes were just built from the current view, and `known` below takes every
        // contact: a full audit could discover no peer this plan does not already route. A
        // header-change hint raised while building the view must not schedule that second pass.
        app.network_route_changes.clear_unknown(local);
        let mut book = Self::default();
        book.local_manifest = Some(routes.authority_manifest_id);
        for route in &routes.delivery {
            if route.owns_removals_only() {
                app.network_route_changes
                    .removal_target(local, route.peer_account(), true);
            }
        }
        book.endpoints = std::mem::take(&mut routes.peer_endpoints);
        book.reports = std::mem::take(&mut routes.peer_reports);
        book.known.extend(book.reports.keys().copied());
        if let Some(projection) = app.network_route_changes.projection(local) {
            book.known.extend(
                projection
                    .snapshot
                    .id_body
                    .contacts
                    .as_slice()
                    .iter()
                    .map(|c| c.peer_account),
            );
        }
        for endpoints in book.endpoints.values() {
            for endpoint in endpoints {
                *book.endpoint_refs.entry(*endpoint).or_default() += 1;
            }
        }
        for endpoint in &routes.sibling_endpoints {
            *book.endpoint_refs.entry(*endpoint).or_default() += 1;
        }
        book
    }

    fn deadline(&mut self, peer: AccountId, at: u64) {
        if let Some(old) = self.peer_deadline.insert(peer, at) {
            self.deadlines.remove(&(old, peer));
        }
        self.deadlines.insert((at, peer));
    }

    /// The wait before `peer`'s next route attempt while it stays unresolved;
    /// each call doubles the one after, up to [`UNRESOLVED_RETRY_MAX_MS`].
    fn next_unresolved_retry(&mut self, peer: AccountId) -> u64 {
        let next = self
            .unresolved_backoff
            .entry(peer)
            .or_insert(UNRESOLVED_RETRY_FIRST_MS);
        let wait = *next;
        *next = wait.saturating_mul(2).min(UNRESOLVED_RETRY_MAX_MS);
        wait
    }

    /// Forgets what `peer`'s earlier passes settled: it changed, or resolved.
    fn peer_changed(&mut self, peer: AccountId) {
        self.unresolved_backoff.remove(&peer);
        self.retirement_settled.remove(&peer);
    }

    fn select(
        &mut self,
        app: &HubApp,
        local: AccountId,
        now: u64,
    ) -> (Vec<(AccountId, bool)>, u64) {
        let (dirty, unknown, epoch) = app.network_route_changes.drain(local, POINT_BUDGET);
        if unknown {
            if self.audit_active {
                self.audit_again = true;
            } else {
                self.audit_active = true;
                self.audit_after = None;
            }
        }
        let mut selected: BTreeMap<_, _> = dirty.into_iter().map(|peer| (peer, true)).collect();
        while selected.len() < POINT_BUDGET {
            let Some(&(at, peer)) = self.deadlines.first() else {
                break;
            };
            if at > now {
                break;
            }
            self.deadlines.remove(&(at, peer));
            self.peer_deadline.remove(&peer);
            selected.entry(peer).or_insert(false);
        }
        if self.audit_active {
            let projection = app.network_route_changes.projection(local);
            let contacts = projection
                .as_ref()
                .map(|projection| projection.snapshot.id_body.contacts.as_slice())
                .unwrap_or(&[]);
            use std::ops::Bound::{Excluded, Unbounded};
            while selected.len() < POINT_BUDGET {
                let retained = match self.audit_after {
                    Some(peer) => self.known.range((Excluded(peer), Unbounded)).next(),
                    None => self.known.first(),
                }
                .copied();
                let first = self.audit_after.map_or(0, |peer| {
                    contacts.partition_point(|contact| contact.peer_account <= peer)
                });
                let projected = contacts.get(first).map(|contact| contact.peer_account);
                let next = match (retained, projected) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, None) => a,
                    (None, b) => b,
                };
                let Some(peer) = next else {
                    self.audit_active = std::mem::take(&mut self.audit_again);
                    self.audit_after = None;
                    break;
                };
                self.audit_after = Some(peer);
                selected.entry(peer).or_insert(false);
            }
        }
        (selected.into_iter().collect(), epoch)
    }

    fn wake_next(&mut self, app: &Arc<HubApp>, local: AccountId) {
        if let Some(wake) = self.wake.take() {
            wake.abort();
        }
        let after = if self.audit_active || app.network_route_changes.has_pending(local) {
            Some(Duration::ZERO)
        } else {
            self.deadlines
                .first()
                .map(|(at, _)| Duration::from_millis(at.saturating_sub(now_ms().unwrap_or(0))))
        };
        let Some(after) = after else {
            return;
        };
        let app = Arc::downgrade(app);
        self.wake = Some(tokio::spawn(async move {
            if after.is_zero() {
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep(after).await;
            }
            if let Some(app) = app.upgrade() {
                let _ = app
                    .state_invalidations
                    .publish(local, [crate::StateInvalidationScope::NetworkRoutes]);
            }
        }));
    }

    fn update_endpoints(&mut self, app: &HubApp, peer: AccountId, new: BTreeSet<IrohEndpointId>) {
        let old = self.endpoints.insert(peer, new.clone()).unwrap_or_default();
        let mut removed = Vec::new();
        let mut added = Vec::new();
        for endpoint in old.difference(&new) {
            if let Some(count) = self.endpoint_refs.get_mut(endpoint) {
                *count -= 1;
                if *count == 0 {
                    self.endpoint_refs.remove(endpoint);
                    removed.push(*endpoint);
                }
            }
        }
        for endpoint in new.difference(&old) {
            let count = self.endpoint_refs.entry(*endpoint).or_default();
            if *count == 0 {
                added.push(*endpoint);
            }
            *count += 1;
        }
        app.known_peer_endpoints().update(
            KnownPeerGroup::Account,
            removed
                .into_iter()
                .filter_map(|id| iroh::EndpointId::from_bytes(id.as_bytes()).ok()),
            added
                .into_iter()
                .filter_map(|id| iroh::EndpointId::from_bytes(id.as_bytes()).ok()),
        );
    }
}

pub(super) async fn reconcile(
    runtime: &mut AccountNetworkRuntime,
) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
    let result = reconcile_inner(runtime).await;
    let local = runtime.identity().account_id();
    // SW-26: a failed pass leaves its pending peers in place; the supervisor's
    // failure backoff asks for the next pass. Waking now would retry at once.
    if result.is_ok() {
        runtime.route_reconcile.wake_next(&runtime.app, local);
    }
    result
}

async fn reconcile_inner(
    runtime: &mut AccountNetworkRuntime,
) -> Result<AccountNetworkReconcileReport, AccountNetworkRuntimeError> {
    let identity = runtime.identity();
    let local = identity.account_id();
    // A route admitted from the account authority record after the plan was built is absent
    // from the incremental book; only a full plan adds its account sync route. The request
    // survives a failed full plan so the next pass rebuilds instead of learning nothing.
    if runtime
        .app
        .network_route_changes
        .full_reconcile_pending(local)
    {
        let result = runtime.reconcile_routes_full().await;
        if matches!(
            result,
            Ok(_) | Err(AccountNetworkRuntimeError::AuthorityChanged { .. })
        ) {
            runtime
                .app
                .network_route_changes
                .clear_full_reconcile(local);
        }
        return result;
    }
    #[cfg(test)]
    if route_rebuild_race_is_forced(local) {
        return runtime.reconcile_routes_full().await;
    }
    let authority = runtime.app.current_manifest_authority(local)?;
    if authority.manifest().manifest_id != runtime.authority_manifest_id {
        return Err(AccountNetworkRuntimeError::AuthorityChanged {
            started_manifest_id: runtime.authority_manifest_id,
            current_manifest_id: authority.manifest().manifest_id,
        });
    }
    if runtime.route_reconcile.local_manifest != Some(runtime.authority_manifest_id) {
        return runtime.reconcile_routes_full().await;
    }
    runtime.retry_optional_subsystems().await;
    let cached = runtime.app.network_route_changes.published(local);
    let current = match cached.as_ref() {
        Some((_, receipt)) => runtime
            .app
            .store()
            .account_views()
            .receipt_is_current(receipt)
            .map_err(hub_store::AccountViewCheckpointStoreError::from)
            .map_err(crate::RebuildAccountViewError::from)?,
        None => false,
    };
    let (projection, receipt) = if current {
        cached.expect("current cached projection exists")
    } else {
        let rebuilt = runtime.app.rebuild_account_view(local)?;
        #[cfg(test)]
        {
            runtime.route_reconcile.work.checkpoint_bytes +=
                encode_canonical_body(&rebuilt).map_or(0, |bytes| bytes.len());
        }
        #[cfg(not(test))]
        let _ = rebuilt;
        runtime
            .app
            .network_route_changes
            .published(local)
            .expect("successful publication remembered exact receipt")
    };
    if !runtime
        .app
        .store()
        .account_views()
        .receipt_is_current(&receipt)
        .map_err(hub_store::AccountViewCheckpointStoreError::from)
        .map_err(crate::RebuildAccountViewError::from)?
    {
        runtime.app.network_route_changes.unknown(local);
        runtime.route_reconcile.audit_active = true;
        return Ok(AccountNetworkReconcileReport {
            routes: runtime.route_report,
            ..Default::default()
        });
    }
    #[cfg(test)]
    let now = runtime.route_reconcile.clock.map_or_else(now_ms, Ok)?;
    #[cfg(not(test))]
    let now = now_ms()?;
    // AP-1: one read of the view's own relationship heads serves every blocked or ignored peer
    // in this pass, so none reads the account view again to find what it owes.
    let heads_by_peer =
        crate::relationship_authoring::relationship_heads_by_peer(projection.checkpoint(), local);
    let (peers, _epoch) = runtime.route_reconcile.select(&runtime.app, local, now);
    let mut result = AccountNetworkReconcileReport {
        routes: runtime.route_report,
        ..AccountNetworkReconcileReport::default()
    };
    let mut maintenance_peers = Vec::new();
    // AP-1 (REL-3): one evidence load and one batch of removals for every blocked or ignored
    // peer of the pass, before any removal makes the pass's checkpoint's evidence stale.
    let contacts = projection.checkpoint().snapshot.id_body.contacts.as_slice();
    let owed_peers: Vec<_> = peers
        .iter()
        .filter_map(|(peer, _)| {
            contacts
                .binary_search_by_key(peer, |contact| contact.peer_account)
                .ok()
                .and_then(|index| contacts.get(index))
                .filter(|contact| {
                    contact.state == ContactState::BLOCKED || contact.state == ContactState::IGNORED
                })
                .map(|_| *peer)
        })
        .collect();
    if !owed_peers.is_empty() {
        match runtime
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &runtime.server.signing_device(),
                projection.checkpoint(),
                &heads_by_peer,
                &owed_peers,
                now,
            ) {
            Ok(0) => {}
            Ok(written) => tracing::info!(
                written,
                "account network: ended friendships a block or an ignore owed"
            ),
            Err(error) => tracing::warn!(
                %error,
                "account network: owed friendship removals wait for the next pass"
            ),
        }
    }
    for (peer, _) in &peers {
        runtime
            .route_reconcile
            .deadline(*peer, now.saturating_add(2000));
    }
    for (peer, fresh) in peers {
        let epoch = runtime.app.network_route_changes.peer_epoch(local, peer);
        // Errors keep this point retryable even when construction exits before an upsert.
        runtime
            .route_reconcile
            .deadline(peer, now.saturating_add(2000));
        if fresh {
            runtime.route_reconcile.removal_scans.remove(&peer);
            runtime.route_reconcile.peer_changed(peer);
        }
        let contacts = projection.checkpoint().snapshot.id_body.contacts.as_slice();
        let contact = contacts
            .binary_search_by_key(&peer, |contact| contact.peer_account)
            .ok()
            .map(|index| &contacts[index]);
        // Grant follows friendship: a peer the view no longer lists as accepted or pending
        // keeps no mailbox write grant here.
        if fresh
            && contact.is_none_or(|contact| {
                contact.state != ContactState::ACCEPTED && contact.state != ContactState::PENDING
            })
        {
            runtime
                .app
                .friend_private_decisions()
                .revoke_grants_of_ended_peer(&runtime.server.signing_device(), peer);
        }
        #[cfg(test)]
        {
            runtime.route_reconcile.work.contacts += 1;
        }
        if contact.is_some() || runtime.delivery_peers.contains(&peer) {
            runtime.route_reconcile.known.insert(peer);
        }
        let ordinary = contact
            .is_some_and(|c| c.state == ContactState::PENDING || c.state == ContactState::ACCEPTED);
        let mut removal = None;
        if !ordinary {
            let found = match runtime.route_reconcile.scan_removal(
                &runtime.app,
                &runtime.server.signing_device(),
                &projection,
                peer,
                now,
            ) {
                Ok(found) => found,
                Err(error) => {
                    defer_failed_peer(&mut runtime.route_reconcile, peer, now, &error);
                    continue;
                }
            };
            let Some(found) = found else {
                // The contact ended; its ordinary route must not stand while the bounded
                // removal scan still walks the pending prefix. The next pass installs the
                // removal-only route once the scan finds it.
                if contact.is_none() {
                    runtime.route_reconcile.states.remove(&peer);
                }
                continue;
            };
            removal = found;
        }
        let removal_only = removal.is_some();
        let mut planned = match plan_peer(
            &runtime.app,
            identity,
            runtime.server.signing_device(),
            &authority,
            &projection,
            contact,
            peer,
            ordinary,
            removal,
            now,
            &mut runtime.route_reconcile,
        ) {
            Ok(planned) => planned,
            Err(error) => {
                defer_failed_peer(&mut runtime.route_reconcile, peer, now, &error);
                continue;
            }
        };
        if planned.report.unresolved_delivery_peers == 0 {
            runtime.route_reconcile.unresolved_backoff.remove(&peer);
        }
        if runtime.app.network_route_changes.peer_epoch(local, peer) != epoch
            || !runtime
                .app
                .store()
                .account_views()
                .receipt_is_current(&receipt)
                .map_err(hub_store::AccountViewCheckpointStoreError::from)
                .map_err(crate::RebuildAccountViewError::from)?
        {
            runtime.app.notify_network_route_peer_changed(local, peer);
            continue;
        }
        let unchanged = planned.report.unresolved_delivery_peers == 0
            && runtime
                .route_reconcile
                .states
                .get(&peer)
                .is_some_and(|old| {
                    old.input_hash == planned.input_hash
                        && match (&old.route, &planned.route) {
                            (Some(a), Some(b)) => a.same_route_as(b),
                            (None, None) => true,
                            _ => false,
                        }
                });
        if unchanged {
            if planned.report.unresolved_delivery_peers == 0
                && runtime.route_reconcile.peer_deadline.get(&peer)
                    == Some(&now.saturating_add(2000))
            {
                runtime.route_reconcile.peer_deadline.remove(&peer);
                runtime
                    .route_reconcile
                    .deadlines
                    .remove(&(now.saturating_add(2000), peer));
            }
            continue;
        }
        #[cfg(test)]
        if let Some((entered, release)) = runtime.route_reconcile.before_install.take() {
            let _ = entered.send(());
            let _ = release.await;
        }
        if let Some(route) = planned.route.as_ref() {
            match runtime.delivery_retry.upsert_route(route.clone()).await {
                Ok(true) => runtime.app.signal_delivery_retry(local, peer),
                Ok(false) => {}
                Err(error @ DeliveryRetryRuntimeError::RouteCapacityExceeded) => {
                    let error = AccountNetworkRuntimeError::from(error);
                    defer_failed_peer(&mut runtime.route_reconcile, peer, now, &error);
                    continue;
                }
                Err(error) => return Err(error.into()),
            }
            runtime.delivery_peers.insert(peer);
            result.delivery_routes_applied += 1;
        } else if runtime.delivery_peers.remove(&peer) {
            runtime.delivery_retry.remove_route(local, peer).await?;
            result.delivery_routes_removed += 1;
        }
        let stale = runtime
            .manifest_routes
            .range(
                (peer, DeviceId::from_bytes([0; 32]), 0)
                    ..=(peer, DeviceId::from_bytes([0xff; 32]), u32::MAX),
            )
            .map(|(key, _)| *key)
            .collect::<Vec<_>>();
        for key in stale {
            if !planned.refresh.contains_key(&key) {
                runtime
                    .manifest_refresh
                    .remove_route(key.0, key.1, key.2)
                    .await?;
                runtime.manifest_routes.remove(&key);
                result.manifest_routes_removed += 1;
            }
        }
        for (key, route) in std::mem::take(&mut planned.refresh) {
            runtime.manifest_refresh.upsert_route(route.clone()).await?;
            runtime.manifest_routes.insert(key, route);
            result.manifest_routes_applied += 1;
        }
        if runtime.app.network_route_changes.peer_epoch(local, peer) != epoch
            || !runtime
                .app
                .store()
                .account_views()
                .receipt_is_current(&receipt)
                .map_err(hub_store::AccountViewCheckpointStoreError::from)
                .map_err(crate::RebuildAccountViewError::from)?
        {
            runtime.app.notify_network_route_peer_changed(local, peer);
            continue;
        }
        if planned.report.unresolved_delivery_peers == 0
            && runtime.route_reconcile.peer_deadline.get(&peer) == Some(&now.saturating_add(2000))
        {
            runtime.route_reconcile.peer_deadline.remove(&peer);
            runtime
                .route_reconcile
                .deadlines
                .remove(&(now.saturating_add(2000), peer));
        }
        runtime
            .route_reconcile
            .update_endpoints(&runtime.app, peer, planned.endpoints);
        runtime
            .app
            .network_route_changes
            .removal_target(local, peer, removal_only);
        let old = runtime
            .route_reconcile
            .reports
            .insert(peer, planned.report)
            .unwrap_or_default();
        runtime.route_report.delivery_routes = runtime
            .route_report
            .delivery_routes
            .saturating_sub(old.delivery_routes)
            .saturating_add(planned.report.delivery_routes);
        runtime.route_report.direct_only_peers = runtime
            .route_report
            .direct_only_peers
            .saturating_sub(old.direct_only_peers)
            .saturating_add(planned.report.direct_only_peers);
        runtime.route_report.unresolved_delivery_peers = runtime
            .route_report
            .unresolved_delivery_peers
            .saturating_sub(old.unresolved_delivery_peers)
            .saturating_add(planned.report.unresolved_delivery_peers);
        runtime.route_report.manifest_refresh_routes = runtime.manifest_routes.len() as u16;
        runtime.route_reconcile.states.insert(
            peer,
            PeerState {
                input_hash: planned.input_hash,
                route: planned.route,
            },
        );
        // Route installation/removal is complete and no book/close/registry
        // guard is held here. Only an ended known peer with a completed bounded
        // pending-control scan can trigger private terminal retirement, once
        // per change of the peer, and only when the current view shows it can
        // retire at all: each attempt rebuilds the whole view.
        if !ordinary
            && !removal_only
            // Test 0.0.1 #62: an ignored request stays listed until the reader removes it.
            && contact.is_none_or(|contact| {
                contact.state != ContactState::BLOCKED && contact.state != ContactState::IGNORED
            })
            && runtime.route_reconcile.known.contains(&peer)
            && !runtime.route_reconcile.retirement_settled.contains(&peer)
            && retirement_possible(&projection, local, peer, contact)
            && runtime.app.network_route_changes.peer_epoch(local, peer) == epoch
            && runtime
                .app
                .store()
                .account_views()
                .receipt_is_current(&receipt)
                .map_err(hub_store::AccountViewCheckpointStoreError::from)
                .map_err(crate::RebuildAccountViewError::from)?
        {
            maintenance_peers.push(peer);
            #[cfg(test)]
            {
                runtime.route_reconcile.work.retirements += 1;
            }
            match runtime
                .app
                .friend_private_decisions()
                .forget_or_retire_ended(&runtime.server.signing_device(), peer, now)
            {
                Ok(_) => {
                    runtime.route_reconcile.retirement_settled.insert(peer);
                }
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        ?peer,
                        "relationship retirement deferred; signed history retained"
                    );
                    // An unchanged peer is skipped, so forget what was applied and come back.
                    runtime.route_reconcile.states.remove(&peer);
                    runtime
                        .route_reconcile
                        .deadline(peer, now.saturating_add(RETIREMENT_RETRY_MS));
                }
            }
        }
    }
    // Terminal maintenance may commit a source/document/flag and then fail
    // its best-effort publication. Its evidence write invalidates the view
    // used above even though route removal itself succeeded. Coalesce at
    // most one refresh for this bounded point batch, and retain changed
    // points for a fresh route pass even when rebuilding returns an error.
    if !maintenance_peers.is_empty()
        && !runtime
            .app
            .store()
            .account_views()
            .receipt_is_current(&receipt)
            .map_err(hub_store::AccountViewCheckpointStoreError::from)
            .map_err(crate::RebuildAccountViewError::from)?
    {
        for peer in maintenance_peers {
            runtime.app.notify_network_route_peer_changed(local, peer);
        }
        let latest_current = match runtime.app.network_route_changes.published(local) {
            Some((_, latest)) => runtime
                .app
                .store()
                .account_views()
                .receipt_is_current(&latest)
                .map_err(hub_store::AccountViewCheckpointStoreError::from)
                .map_err(crate::RebuildAccountViewError::from)?,
            None => false,
        };
        if !latest_current {
            let rebuilt = runtime.app.rebuild_account_view(local)?;
            #[cfg(test)]
            {
                runtime.route_reconcile.work.checkpoint_bytes +=
                    encode_canonical_body(&rebuilt).map_or(0, |bytes| bytes.len());
            }
            #[cfg(not(test))]
            let _ = rebuilt;
        }
    }
    result.routes = runtime.route_report;
    Ok(result)
}

/// Whether `peer`'s ended relationship can retire by what `projection` shows:
/// no contact or an ignored one, and between one and [`MAX_RETIREMENT_HEADS`]
/// relationship heads -- what `retire_ended` checks on a rebuilt view.
fn retirement_possible(
    projection: &hub_viewbase::ValidatedAccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
    contact: Option<&hub_core::view::ContactView>,
) -> bool {
    if contact.is_some_and(|contact| contact.state != ContactState::IGNORED) {
        return false;
    }
    let mut heads = projection
        .checkpoint()
        .snapshot
        .id_body
        .relationship_heads
        .as_slice()
        .iter()
        .filter(|head| {
            (head.event_account == local && head.peer_account == peer)
                || (head.event_account == peer && head.peer_account == local)
        })
        .map(|head| head.event_id)
        .collect::<Vec<_>>();
    heads.sort();
    heads.dedup();
    (1..=MAX_RETIREMENT_HEADS).contains(&heads.len())
}

/// What one peer's point pass plans: its delivery route, its contact refresh routes, the
/// endpoints it makes known, its report, and the hash of the inputs it was planned from.
#[derive(Default)]
struct PointPlan {
    route: Option<DeliveryRetryRoute>,
    refresh: BTreeMap<(AccountId, DeviceId, u32), ManifestRefreshRetryRoute>,
    endpoints: BTreeSet<IrohEndpointId>,
    report: AccountNetworkRouteReport,
    input_hash: [u8; 32],
}

/// One peer's planning or install failed: it waits out its own doubling backoff while the
/// rest of the batch goes on (one bad record never fails a pass).
fn defer_failed_peer(
    book: &mut RouteReconcileBook,
    peer: AccountId,
    now: u64,
    error: &AccountNetworkRuntimeError,
) {
    let wait = book.next_unresolved_retry(peer);
    tracing::warn!(
        ?peer,
        ?error,
        retry_in_ms = wait,
        "account network: a peer's route is deferred"
    );
    book.deadline(peer, now.saturating_add(wait));
}

#[allow(clippy::too_many_arguments)]
fn plan_peer(
    app: &Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    authority: &CurrentManifestAuthority,
    projection: &hub_viewbase::ValidatedAccountViewCheckpoint,
    contact: Option<&hub_core::view::ContactView>,
    peer: AccountId,
    ordinary: bool,
    removal: Option<DeliveryId>,
    now: u64,
    book: &mut RouteReconcileBook,
) -> Result<PointPlan, AccountNetworkRuntimeError> {
    let local = identity.account_id();
    let removal_only = removal.is_some();
    let planned = if ordinary || removal_only {
        #[cfg(test)]
        {
            book.work.cards += 1;
        }
        let prepared = app
            .store()
            .peer_destinations()
            .prepare_current(local, peer, None)
            .map_err(|error| {
                DeliveryRetryRuntimeError::Delivery(crate::DeliveryRetryError::PeerDestination(
                    error,
                ))
            })
            .and_then(|prepared| {
                DeliveryRetryRoute::new_for_prepared_destination(
                    app,
                    Arc::clone(&device),
                    &prepared,
                    now,
                )
                .map(|(route, expires)| (prepared, route, expires))
            });
        match prepared {
            Ok((prepared, route, expires)) => {
                let card = prepared.card();
                let mut route = route;
                let direct_only = false;
                route = route.with_mailbox(app, Arc::clone(&device))?;
                if let Some(delivery) = removal {
                    route = route.for_owned_removal(delivery);
                }
                let mut hash = blake3::Hasher::new();
                hash.update(
                    &encode_canonical_body(card)
                        .map_err(|_| DeliveryRetryRuntimeError::InvalidRoute)?,
                );
                hash.update(
                    &encode_canonical_body(prepared.manifest())
                        .map_err(|_| DeliveryRetryRuntimeError::InvalidRoute)?,
                );
                if let Some(contact) = contact {
                    hash.update(
                        &encode_canonical_body(contact)
                            .map_err(|_| DeliveryRetryRuntimeError::InvalidRoute)?,
                    );
                }
                hash.update(authority.manifest().manifest_id.as_bytes());
                hash.update(&[u8::from(removal_only)]);
                let needs_ticket = contact.is_some_and(|c| c.state == ContactState::ACCEPTED)
                    && app
                        .store()
                        .mailbox()
                        .needs_ticket_refresh(local, peer)
                        .unwrap_or(false);
                hash.update(&[u8::from(needs_ticket)]);
                let mut refresh = BTreeMap::new();
                if needs_ticket {
                    let signer = &card.unsigned;
                    refresh.insert(
                        (
                            peer,
                            signer.signer_device_id,
                            signer.signer_device_generation,
                        ),
                        ManifestRefreshRetryRoute::new_for_contact(
                            local,
                            peer,
                            signer.signer_device_id,
                            signer.signer_device_generation,
                            device_destination(signer.iroh_endpoint_id, signer.route.as_ref())?,
                        )
                        .requiring_ticket(),
                    );
                }
                if let Some(delivery) = removal {
                    hash.update(delivery.as_bytes());
                }
                if let Some(expires) = expires {
                    book.deadline(peer, expires);
                }
                let endpoints = if contact.is_some_and(|c| c.state == ContactState::ACCEPTED) {
                    prepared
                        .manifest()
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .map(|d| d.iroh_endpoint_id)
                        .collect()
                } else {
                    BTreeSet::new()
                };
                #[cfg(test)]
                {
                    book.work.builds += 1;
                }
                PointPlan {
                    route: Some(route),
                    report: AccountNetworkRouteReport {
                        delivery_routes: 1,
                        direct_only_peers: u16::from(direct_only),
                        manifest_refresh_routes: refresh.len() as u16,
                        ..Default::default()
                    },
                    refresh,
                    endpoints,
                    input_hash: *hash.finalize().as_bytes(),
                }
            }
            Err(error) if is_unresolved_contact_route(&error) => {
                let chosen = BTreeSet::from([peer]);
                let removals = removal
                    .map(|delivery| (peer, delivery))
                    .into_iter()
                    .collect();
                let routes = build_routes_selected(
                    app,
                    identity,
                    Arc::clone(&device),
                    authority,
                    projection.checkpoint(),
                    Some(&chosen),
                    &removals,
                    false,
                )?;
                let wait = book.next_unresolved_retry(peer);
                tracing::debug!(
                    ?peer,
                    retry_in_ms = wait,
                    "account network: a peer's route is pending"
                );
                book.deadline(peer, now.saturating_add(wait));
                PointPlan {
                    route: routes.delivery.into_iter().next(),
                    refresh: routes.manifest_refresh,
                    endpoints: routes.known_endpoints,
                    report: routes.report,
                    input_hash: [0; 32],
                }
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        PointPlan::default()
    };

    Ok(planned)
}

#[cfg(test)]
#[path = "route_reconcile_tests.rs"]
mod tests;
