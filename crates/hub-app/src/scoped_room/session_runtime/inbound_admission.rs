//! Pending transport admission, before a scoped Hello proves room membership.

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, IrohEndpointId, RoomId},
    room_scoped_session::RoomScopedCloseCode,
};
use hub_net::{KnownPeerEndpoints, KnownPeerGroup, ScopedLink};
use hub_store::RoomAccountAuthorityStamp;

use crate::HubApp;

use super::super::session::{PendingScopedLink, SCOPED_SESSION_ACCEPT_DEADLINE};
use super::{
    MAX_INBOUND_ACCEPTS, MAX_INBOUND_ACCEPTS_PER_ENDPOINT, MAX_UNKNOWN_INBOUND_ACCEPTS,
    MAX_UNKNOWN_INBOUND_ACCEPTS_PER_SOURCE, MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS, SharedDirectory,
    UNKNOWN_INBOUND_FIRST_STREAM_DEADLINE, blocks, governance, space_directory,
};

#[derive(Default)]
pub(super) struct InboundAcceptPool {
    counts: Arc<Mutex<AcceptCounts>>,
}

#[derive(Default)]
struct AcceptCounts {
    total: usize,
    unknown: usize,
    /// Unknown accepts that carry no source address: relayed links, which
    /// all share the relay's address, so no address cap holds them.
    unknown_relayed: usize,
    endpoints: BTreeMap<IrohEndpointId, usize>,
    /// Unknown accepts per source address: fresh endpoint keys cost nothing,
    /// so one host must not hold the whole unknown pool with them.
    sources: BTreeMap<IpAddr, usize>,
}

struct AcceptPermit {
    counts: Arc<Mutex<AcceptCounts>>,
    endpoint: IrohEndpointId,
    class: AcceptClass,
}

/// What one pending accept counts against beside the pool's total and its
/// endpoint's share.
#[derive(Clone, Copy)]
enum AcceptClass {
    Known,
    /// An unknown direct link, by the address it came from.
    UnknownDirect(IpAddr),
    /// An unknown link with no source address: a relayed one.
    UnknownRelayed,
}

impl InboundAcceptPool {
    fn acquire(
        &self,
        endpoint: IrohEndpointId,
        known: bool,
        source: Option<IpAddr>,
    ) -> Option<AcceptPermit> {
        let class = match (known, source) {
            (true, _) => AcceptClass::Known,
            (false, Some(source)) => AcceptClass::UnknownDirect(source),
            (false, None) => AcceptClass::UnknownRelayed,
        };
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let held = counts.endpoints.get(&endpoint).copied().unwrap_or(0);
        if counts.total >= MAX_INBOUND_ACCEPTS || held >= MAX_INBOUND_ACCEPTS_PER_ENDPOINT {
            return None;
        }
        if !matches!(class, AcceptClass::Known) {
            let class_full = match class {
                AcceptClass::UnknownDirect(source) => {
                    counts.sources.get(&source).copied().unwrap_or(0)
                        >= MAX_UNKNOWN_INBOUND_ACCEPTS_PER_SOURCE
                }
                AcceptClass::UnknownRelayed => {
                    counts.unknown_relayed >= MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS
                }
                AcceptClass::Known => false,
            };
            if counts.unknown >= MAX_UNKNOWN_INBOUND_ACCEPTS || class_full {
                return None;
            }
            counts.unknown += 1;
            match class {
                AcceptClass::UnknownDirect(source) => {
                    *counts.sources.entry(source).or_default() += 1;
                }
                AcceptClass::UnknownRelayed => counts.unknown_relayed += 1,
                AcceptClass::Known => {}
            }
        }
        counts.total += 1;
        counts.endpoints.insert(endpoint, held + 1);
        Some(AcceptPermit {
            counts: Arc::clone(&self.counts),
            endpoint,
            class,
        })
    }

    /// Constructed before spawning: aborting an unpolled task closes its link
    /// and returns every counter just as a polled handshake failure does.
    pub(super) fn admit(
        &self,
        link: Arc<dyn ScopedLink>,
        known: bool,
    ) -> Option<PendingInboundAccept> {
        let Some(permit) = self.acquire(link.remote().endpoint_id(), known, link.source_ip())
        else {
            link.close(
                u32::from(RoomScopedCloseCode::BUSY.code()),
                b"inbound accepts busy",
            );
            return None;
        };
        let guard = PendingScopedLink::new(Arc::clone(&link));
        Some(PendingInboundAccept {
            link,
            guard,
            _permit: permit,
            first_stream_deadline: if known {
                SCOPED_SESSION_ACCEPT_DEADLINE
            } else {
                UNKNOWN_INBOUND_FIRST_STREAM_DEADLINE
            },
        })
    }
}

impl Drop for AcceptPermit {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        counts.total -= 1;
        release(&mut counts.endpoints, self.endpoint);
        match self.class {
            AcceptClass::Known => return,
            AcceptClass::UnknownDirect(source) => release(&mut counts.sources, source),
            AcceptClass::UnknownRelayed => counts.unknown_relayed -= 1,
        }
        counts.unknown -= 1;
    }
}

/// Returns one held slot of `key`, forgetting it at zero.
fn release<K: Ord>(held: &mut BTreeMap<K, usize>, key: K) {
    let count = held.get_mut(&key).unwrap();
    *count -= 1;
    if *count == 0 {
        held.remove(&key);
    }
}

pub(super) struct PendingInboundAccept {
    link: Arc<dyn ScopedLink>,
    guard: PendingScopedLink,
    _permit: AcceptPermit,
    first_stream_deadline: Duration,
}

impl PendingInboundAccept {
    pub(super) fn link(&self) -> Arc<dyn ScopedLink> {
        Arc::clone(&self.link)
    }

    pub(super) fn first_stream_deadline(&self) -> Duration {
        self.first_stream_deadline
    }

    pub(super) fn served(&mut self, code: RoomScopedCloseCode, reason: &'static [u8]) {
        self.guard.served(code, reason);
    }
    pub(super) fn finish(&mut self) {
        self.guard.finish();
    }

    pub(super) fn established(&mut self) {
        self.guard.established();
    }
}

/// Transport endpoint membership is only a scheduling hint. The full scoped
/// handshake still validates account, device generation and room authority.
pub(super) struct KnownInboundEndpoints {
    dirty: bool,
    accounts: AccountEndpoints,
    all_authorities_dirty: bool,
    changed_authorities: BTreeSet<AccountId>,
    index: EndpointIndex,
    /// S5: whether this runtime has replaced the router's member group with
    /// its own set, at start; later passes send only deltas.
    known_peers_replaced: bool,
}

type AccountEndpoints = BTreeMap<AccountId, CachedAccountEndpoints>;

/// B12: each member endpoint's account, kept up to date one account at a
/// time as its cached endpoints change, never rebuilt whole; and what was
/// added and removed since the router last heard
/// ([`KnownInboundEndpoints::take_changed`]).
#[derive(Default)]
struct EndpointIndex {
    /// Every account that lists each endpoint: one endpoint may be shared,
    /// and removing one account's listing hands it to another.
    accounts: BTreeMap<IrohEndpointId, BTreeSet<AccountId>>,
    added: BTreeSet<IrohEndpointId>,
    removed: BTreeSet<IrohEndpointId>,
}

impl EndpointIndex {
    /// `account`'s endpoints went from `old` to `new`.
    fn replace(&mut self, account: AccountId, old: &[IrohEndpointId], new: &[IrohEndpointId]) {
        for endpoint in old.iter().filter(|endpoint| !new.contains(endpoint)) {
            let Some(accounts) = self.accounts.get_mut(endpoint) else {
                continue;
            };
            accounts.remove(&account);
            if accounts.is_empty() {
                self.accounts.remove(endpoint);
                if !self.added.remove(endpoint) {
                    self.removed.insert(*endpoint);
                }
            }
        }
        for endpoint in new.iter().filter(|endpoint| !old.contains(endpoint)) {
            match self.accounts.entry(*endpoint) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(BTreeSet::from([account]));
                    if !self.removed.remove(endpoint) {
                        self.added.insert(*endpoint);
                    }
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().insert(account);
                }
            }
        }
    }
}

/// B12: sets `account`'s cached endpoints, or drops them, keeping `index` in
/// step.
fn set_account(
    cached: &mut AccountEndpoints,
    index: &mut EndpointIndex,
    account: AccountId,
    entry: Option<CachedAccountEndpoints>,
) {
    let old = cached
        .remove(&account)
        .map(|previous| previous.endpoints)
        .unwrap_or_default();
    let new = entry
        .as_ref()
        .map(|entry| entry.endpoints.as_slice())
        .unwrap_or_default();
    index.replace(account, &old, new);
    if let Some(entry) = entry {
        cached.insert(account, entry);
    }
}

struct CachedAccountEndpoints {
    rooms: Vec<RoomId>,
    endpoints: Vec<IrohEndpointId>,
    stamp: RoomAccountAuthorityStamp,
}

impl Default for KnownInboundEndpoints {
    fn default() -> Self {
        Self {
            dirty: true,
            accounts: BTreeMap::new(),
            all_authorities_dirty: true,
            changed_authorities: BTreeSet::new(),
            index: EndpointIndex::default(),
            known_peers_replaced: false,
        }
    }
}

impl KnownInboundEndpoints {
    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn invalidate_authority(&mut self, account: AccountId) {
        self.dirty = true;
        self.changed_authorities.insert(account);
    }

    pub(super) fn invalidate_all(&mut self) {
        self.dirty = true;
        self.all_authorities_dirty = true;
    }

    pub(super) fn contains(
        &mut self,
        app: &Arc<HubApp>,
        local_account: AccountId,
        directory: &SharedDirectory,
        endpoint: IrohEndpointId,
    ) -> bool {
        loop {
            let Some(account) = self
                .index
                .accounts
                .get(&endpoint)
                .and_then(|accounts| accounts.iter().next().copied())
            else {
                // A stranger costs one cached lookup, including while flooding.
                return false;
            };
            let stamp = match account_stamp(app, local_account, account) {
                Ok(stamp) => stamp,
                Err(_) => {
                    set_account(&mut self.accounts, &mut self.index, account, None);
                    continue;
                }
            };
            if blocks::is_blocked(app, account) {
                set_account(&mut self.accounts, &mut self.index, account, None);
                continue;
            }
            if stamp.has_governance()
                && self
                    .accounts
                    .get(&account)
                    .is_some_and(|cached| cached.stamp == stamp)
            {
                return true;
            }
            // A public HubCard/bootstrap import may update root authority without
            // a room broadcast. Only this endpoint's account gets re-resolved.
            // Without durable evidence, the process-local registry is checked too.
            self.invalidate_authority(account);
            self.refresh(app, local_account, directory);
            if self
                .accounts
                .get(&account)
                .is_some_and(|cached| cached.endpoints.contains(&endpoint))
            {
                return true;
            }
        }
    }

    pub(super) fn refresh(
        &mut self,
        app: &Arc<HubApp>,
        local_account: AccountId,
        directory: &SharedDirectory,
    ) {
        self.refresh_with(|accounts, index, all_changed, changed| {
            let directory = directory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            collect_known_endpoints(
                app,
                local_account,
                directory.as_deref(),
                accounts,
                index,
                all_changed,
                changed,
            );
        });
    }

    fn refresh_with(
        &mut self,
        load: impl FnOnce(&mut AccountEndpoints, &mut EndpointIndex, bool, &BTreeSet<AccountId>),
    ) {
        if self.dirty {
            load(
                &mut self.accounts,
                &mut self.index,
                self.all_authorities_dirty,
                &self.changed_authorities,
            );
            self.dirty = false;
            self.all_authorities_dirty = false;
            self.changed_authorities.clear();
        }
    }

    /// S5: replaces the router's member group with this runtime's endpoints
    /// once at start, then sends only what changed.
    pub(super) fn sync_known_peers(&mut self, known: &KnownPeerEndpoints) {
        let convert = |endpoints: BTreeSet<IrohEndpointId>| {
            endpoints
                .into_iter()
                .filter_map(|endpoint| iroh::EndpointId::from_bytes(endpoint.as_bytes()).ok())
                .collect::<Vec<_>>()
        };
        if !self.known_peers_replaced {
            known.replace(
                KnownPeerGroup::Spaces,
                convert(self.index.accounts.keys().copied().collect()),
            );
            self.known_peers_replaced = true;
            let _ = self.take_changed();
            return;
        }
        if let Some((added, removed)) = self.take_changed() {
            known.update(KnownPeerGroup::Spaces, convert(removed), convert(added));
        }
    }

    /// R-NET-1: the members' endpoints added and removed since the last
    /// call, for the account router's known peers; `None` when none changed.
    pub(super) fn take_changed(
        &mut self,
    ) -> Option<(BTreeSet<IrohEndpointId>, BTreeSet<IrohEndpointId>)> {
        if self.index.added.is_empty() && self.index.removed.is_empty() {
            return None;
        }
        Some((
            std::mem::take(&mut self.index.added),
            std::mem::take(&mut self.index.removed),
        ))
    }
}

fn account_stamp(
    app: &HubApp,
    local_account: AccountId,
    account: AccountId,
) -> Result<RoomAccountAuthorityStamp, hub_store::StoreError> {
    if account == local_account {
        app.store().local_account_authority_stamp(account)
    } else {
        app.store()
            .peer_account_authority_stamp(local_account, account)
    }
}

fn collect_known_endpoints(
    app: &Arc<HubApp>,
    local_account: AccountId,
    directory: Option<&hub_viewbase::SpaceDirectoryReduction>,
    cached: &mut AccountEndpoints,
    index: &mut EndpointIndex,
    all_changed: bool,
    changed: &BTreeSet<AccountId>,
) {
    let Ok(rooms) = app.store().room_scoped_known_rooms() else {
        let gone: Vec<AccountId> = cached.keys().copied().collect();
        for account in gone {
            set_account(cached, index, account, None);
        }
        return;
    };
    let blocked = blocks::blocked_accounts(app);
    let mut accounts: BTreeMap<AccountId, Vec<RoomId>> = BTreeMap::new();
    for room in rooms {
        let Ok(state) = governance::state(app, room) else {
            continue;
        };
        if state.is_archived()
            || !state.is_member(local_account)
            || directory.is_some_and(|directory| {
                space_directory::space_hidden(directory, &state, local_account)
            })
        {
            continue;
        }
        for (account, _) in state.members() {
            if !blocked.contains(&account) {
                accounts.entry(account).or_default().push(room);
            }
        }
    }
    // Resolve each account once where possible, including the local account's
    // active siblings. These existing helpers use root-validated authority,
    // never arrival-ordered endpoint hints from directory records or HubCards.
    let gone: Vec<AccountId> = cached
        .keys()
        .filter(|account| !accounts.contains_key(account))
        .copied()
        .collect();
    for account in gone {
        set_account(cached, index, account, None);
    }
    for (account, rooms) in accounts {
        if !all_changed
            && !changed.contains(&account)
            && cached
                .get(&account)
                .is_some_and(|previous| previous.rooms == rooms)
        {
            continue;
        }
        let Ok(before) = account_stamp(app, local_account, account) else {
            set_account(cached, index, account, None);
            continue;
        };
        let mut current = Vec::new();
        for room in &rooms {
            if let Ok(active) = app.scoped_rooms().peer_active_endpoint_ids(*room, account)
                && !active.is_empty()
            {
                current = active;
                break;
            }
        }
        let entry = account_stamp(app, local_account, account)
            .is_ok_and(|after| after == before)
            .then_some(CachedAccountEndpoints {
                rooms,
                endpoints: current,
                stamp: before,
            });
        set_account(cached, index, account, entry);
    }
}

#[cfg(test)]
mod tests {
    use hub_net::{MemoryNetwork, ScopedDialer, ScopedListener, endpoint_addr_from_id};

    use super::*;

    fn endpoint(marker: u8) -> IrohEndpointId {
        IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(&[marker; 32])
                .public()
                .as_bytes(),
        )
    }

    fn address(marker: u8) -> Option<IpAddr> {
        Some(IpAddr::from([203, 0, 113, marker]))
    }

    #[test]
    fn pending_accept_per_endpoint_limit_is_independent_of_other_endpoints() {
        let pool = InboundAcceptPool::default();
        let one = pool.acquire(endpoint(1), true, None).unwrap();
        let two = pool.acquire(endpoint(1), false, None).unwrap();
        assert!(pool.acquire(endpoint(1), true, None).is_none());
        let other = pool.acquire(endpoint(2), false, None).unwrap();
        drop(one);
        assert!(pool.acquire(endpoint(1), true, None).is_some());
        drop((two, other));
        assert_eq!(pool.counts.lock().unwrap().total, 0);
    }

    #[test]
    fn pending_unknown_accepts_leave_the_member_reserve_and_global_bound() {
        let pool = InboundAcceptPool::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_UNKNOWN_INBOUND_ACCEPTS {
            let marker = marker as u8;
            held.push(
                pool.acquire(endpoint(marker), false, address(marker))
                    .unwrap(),
            );
        }
        assert!(pool.acquire(endpoint(9), false, address(9)).is_none());
        for marker in 10..10 + MAX_INBOUND_ACCEPTS - MAX_UNKNOWN_INBOUND_ACCEPTS {
            held.push(pool.acquire(endpoint(marker as u8), true, None).unwrap());
        }
        assert!(pool.acquire(endpoint(40), true, None).is_none());
        drop(held.pop());
        assert!(pool.acquire(endpoint(40), true, None).is_some());
        drop(held);
        let counts = pool.counts.lock().unwrap();
        assert_eq!(
            (counts.total, counts.unknown, counts.endpoints.len()),
            (0, 0, 0)
        );
    }

    /// R03: one host cannot hold the unknown pool with fresh keys; it keeps at
    /// most two unknown slots, the rest stay open to other hosts and to links
    /// that carry no source address, and members are not limited by it.
    #[test]
    fn one_source_address_holds_at_most_two_unknown_slots() {
        let pool = InboundAcceptPool::default();
        let host = Some(std::net::IpAddr::from([203, 0, 113, 7]));
        let other = Some(std::net::IpAddr::from([198, 51, 100, 9]));
        let first = pool.acquire(endpoint(1), false, host).unwrap();
        let second = pool.acquire(endpoint(2), false, host).unwrap();
        assert!(pool.acquire(endpoint(3), false, host).is_none());
        let elsewhere = pool.acquire(endpoint(4), false, other).unwrap();
        let unaddressed = pool.acquire(endpoint(5), false, None).unwrap();
        let member = pool.acquire(endpoint(6), true, host).unwrap();
        drop(first);
        let again = pool.acquire(endpoint(3), false, host).unwrap();
        drop((second, elsewhere, unaddressed, member, again));
        let counts = pool.counts.lock().unwrap();
        assert_eq!(
            (counts.total, counts.unknown, counts.sources.len()),
            (0, 0, 0)
        );
    }

    /// R-NET-2: relayed links share their relay's address, so no address cap
    /// holds them; together they keep at most half of the unknown pool, and
    /// direct newcomers and members still get in.
    #[test]
    fn relayed_unknowns_hold_at_most_their_share_of_the_unknown_pool() {
        let pool = InboundAcceptPool::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS {
            held.push(pool.acquire(endpoint(marker as u8), false, None).unwrap());
        }
        assert!(pool.acquire(endpoint(40), false, None).is_none());
        for marker in 50..50 + (MAX_UNKNOWN_INBOUND_ACCEPTS - MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS) {
            let marker = marker as u8;
            held.push(
                pool.acquire(endpoint(marker), false, address(marker))
                    .unwrap(),
            );
        }
        assert!(pool.acquire(endpoint(41), false, address(41)).is_none());
        held.push(pool.acquire(endpoint(42), true, None).unwrap());
        drop(held.remove(0));
        assert!(pool.acquire(endpoint(40), false, None).is_some());
        drop(held);
        let counts = pool.counts.lock().unwrap();
        assert_eq!(
            (
                counts.total,
                counts.unknown,
                counts.unknown_relayed,
                counts.sources.len()
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn pending_accept_class_snapshot_is_released_independently_of_later_policy() {
        let pool = InboundAcceptPool::default();
        let unknown = pool.acquire(endpoint(1), false, None).unwrap();
        let known = pool.acquire(endpoint(1), true, None).unwrap();
        drop(unknown);
        assert_eq!(pool.counts.lock().unwrap().unknown, 0);
        drop(known);
        assert_eq!(pool.counts.lock().unwrap().total, 0);
    }

    #[test]
    fn known_endpoint_authority_is_loaded_only_after_policy_invalidation() {
        let mut known = KnownInboundEndpoints::default();
        let directory = tempfile::tempdir().unwrap();
        let store = hub_store::Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([93; 32]);
        let stamp = store.local_account_authority_stamp(account).unwrap();
        let mut reads = 0;
        for _ in 0..100 {
            known.refresh_with(|accounts, index, _, _| {
                reads += 1;
                set_account(
                    accounts,
                    index,
                    account,
                    Some(CachedAccountEndpoints {
                        rooms: vec![RoomId::from_bytes([94; 32])],
                        endpoints: vec![endpoint(1)],
                        stamp: stamp.clone(),
                    }),
                );
            });
        }
        assert_eq!(reads, 1);
        assert!(known.index.accounts.contains_key(&endpoint(1)));
        assert_eq!(
            known.take_changed(),
            Some((BTreeSet::from([endpoint(1)]), BTreeSet::new()))
        );
        known.invalidate();
        known.refresh_with(|accounts, index, _, _| {
            reads += 1;
            set_account(
                accounts,
                index,
                account,
                Some(CachedAccountEndpoints {
                    rooms: vec![RoomId::from_bytes([94; 32])],
                    endpoints: vec![endpoint(2)],
                    stamp,
                }),
            );
        });
        assert_eq!(reads, 2);
        assert!(!known.index.accounts.contains_key(&endpoint(1)));
        assert!(known.index.accounts.contains_key(&endpoint(2)));
        // B12: only the change reaches the router.
        assert_eq!(
            known.take_changed(),
            Some((BTreeSet::from([endpoint(2)]), BTreeSet::from([endpoint(1)])))
        );
        assert_eq!(known.take_changed(), None);
    }

    /// S4/B12: an endpoint both accounts list stays known when the first is
    /// removed, handed to the other, and leaves only with the last.
    #[test]
    fn a_shared_endpoint_stays_when_one_of_its_accounts_is_removed() {
        let mut known = KnownInboundEndpoints::default();
        let directory = tempfile::tempdir().unwrap();
        let store = hub_store::Store::open(Some(directory.path())).unwrap();
        let first = AccountId::from_bytes([95; 32]);
        let second = AccountId::from_bytes([96; 32]);
        let room_id = RoomId::from_bytes([97; 32]);
        known.refresh_with(|accounts, index, _, _| {
            for account in [first, second] {
                set_account(
                    accounts,
                    index,
                    account,
                    Some(CachedAccountEndpoints {
                        rooms: vec![room_id],
                        endpoints: vec![endpoint(1)],
                        stamp: store.local_account_authority_stamp(account).unwrap(),
                    }),
                );
            }
        });
        assert_eq!(
            known.index.accounts.get(&endpoint(1)),
            Some(&BTreeSet::from([first, second]))
        );
        assert_eq!(
            known.take_changed(),
            Some((BTreeSet::from([endpoint(1)]), BTreeSet::new()))
        );

        known.invalidate();
        known.refresh_with(|accounts, index, _, _| {
            set_account(accounts, index, first, None);
        });
        assert_eq!(
            known.index.accounts.get(&endpoint(1)),
            Some(&BTreeSet::from([second])),
            "the endpoint is handed to the other account"
        );
        assert_eq!(
            known.take_changed(),
            None,
            "the router hears no change while another account still lists it"
        );

        known.invalidate();
        known.refresh_with(|accounts, index, _, _| {
            set_account(accounts, index, second, None);
        });
        assert!(!known.index.accounts.contains_key(&endpoint(1)));
        assert_eq!(
            known.take_changed(),
            Some((BTreeSet::new(), BTreeSet::from([endpoint(1)])))
        );
    }

    /// S5: a runtime start replaces the router's member group, so a previous
    /// runtime's endpoints go; later passes send only deltas.
    #[test]
    fn known_peers_are_replaced_at_runtime_start_then_follow_deltas() {
        let known = hub_net::KnownPeerEndpoints::default();
        let account = AccountId::from_bytes([98; 32]);
        let directory = tempfile::tempdir().unwrap();
        let store = hub_store::Store::open(Some(directory.path())).unwrap();
        let stamp = store.local_account_authority_stamp(account).unwrap();
        let id = |marker: u8| iroh::EndpointId::from_bytes(endpoint(marker).as_bytes()).unwrap();
        let publish = |known_inbound: &mut KnownInboundEndpoints,
                       endpoints: Vec<IrohEndpointId>| {
            known_inbound.invalidate();
            known_inbound.refresh_with(|accounts, index, _, _| {
                set_account(
                    accounts,
                    index,
                    account,
                    Some(CachedAccountEndpoints {
                        rooms: vec![RoomId::from_bytes([99; 32])],
                        endpoints,
                        stamp: stamp.clone(),
                    }),
                );
            });
            known_inbound.sync_known_peers(&known);
        };

        let mut first = KnownInboundEndpoints::default();
        publish(&mut first, vec![endpoint(1)]);
        assert!(known.contains(&id(1)));

        let mut restarted = KnownInboundEndpoints::default();
        publish(&mut restarted, vec![endpoint(2)]);
        assert!(
            !known.contains(&id(1)),
            "the old runtime's endpoint is gone"
        );
        assert!(known.contains(&id(2)));

        publish(&mut restarted, vec![endpoint(3)]);
        assert!(!known.contains(&id(2)));
        assert!(known.contains(&id(3)));
    }

    async fn pending_link(pool: &InboundAcceptPool) -> (Arc<dyn ScopedLink>, PendingInboundAccept) {
        let network = MemoryNetwork::new();
        let listener = network.listen(endpoint(91), b"pending-admission-test");
        let client = network
            .dialer(endpoint(92))
            .dial(
                endpoint_addr_from_id(endpoint(91)).unwrap(),
                b"pending-admission-test",
            )
            .await
            .unwrap();
        let accepted = listener.accept().await.unwrap();
        (client, pool.admit(accepted, false).unwrap())
    }

    #[tokio::test]
    async fn aborting_an_unpolled_accept_releases_capacity_and_closes_transport() {
        let pool = InboundAcceptPool::default();
        let (client, pending) = pending_link(&pool).await;
        let task = tokio::spawn(async move {
            std::future::pending::<()>().await;
            drop(pending);
        });
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), client.closed())
            .await
            .unwrap();
        let counts = pool.counts.lock().unwrap();
        assert_eq!(
            (counts.total, counts.unknown, counts.endpoints.len()),
            (0, 0, 0)
        );
    }

    #[tokio::test]
    async fn a_panicked_accept_releases_capacity_and_closes_transport() {
        let pool = InboundAcceptPool::default();
        let (client, pending) = pending_link(&pool).await;
        let task = tokio::spawn(async move {
            let _pending = pending;
            panic!("injected inbound accept failure");
        });
        assert!(task.await.unwrap_err().is_panic());
        tokio::time::timeout(Duration::from_secs(1), client.closed())
            .await
            .unwrap();
        assert_eq!(pool.counts.lock().unwrap().total, 0);
    }

    #[tokio::test]
    async fn an_established_accept_releases_pre_auth_capacity_without_closing_transport() {
        let pool = InboundAcceptPool::default();
        let (client, mut pending) = pending_link(&pool).await;
        let established_link = pending.link();
        pending.established();
        drop(pending);
        assert_eq!(pool.counts.lock().unwrap().total, 0);
        assert!(
            tokio::time::timeout(Duration::from_millis(1), client.closed())
                .await
                .is_err()
        );
        established_link.close(0, b"test complete");
    }
    #[tokio::test]
    async fn pending_guard_distinguishes_early_cancellation_served_refusal_and_completion() {
        let pool = InboundAcceptPool::default();
        for state in 0..3 {
            let (client, mut pending) = pending_link(&pool).await;
            if state == 1 {
                pending.served(RoomScopedCloseCode::UNAUTHORIZED, b"removed from room");
            }
            if state == 2 {
                pending.finish();
            }
            drop(pending);
            let closed = tokio::time::timeout(Duration::from_secs(1), client.closed())
                .await
                .unwrap();
            let (code, reason): (_, &[u8]) = match state {
                0 => (RoomScopedCloseCode::PROTOCOL, b"session not established"),
                1 => (RoomScopedCloseCode::UNAUTHORIZED, b"removed from room"),
                _ => (RoomScopedCloseCode::PROTOCOL, b"session refused"),
            };
            assert_eq!(closed.code, u32::from(code.code()));
            assert_eq!(closed.reason, reason);
            assert_eq!(pool.counts.lock().unwrap().total, 0);
        }
    }
}
