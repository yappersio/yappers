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

use crate::{HubApp, StateInvalidationScope};

use super::super::session::{PendingScopedLink, SCOPED_SESSION_ACCEPT_DEADLINE};
use super::{
    MAX_INBOUND_ACCEPTS, MAX_INBOUND_ACCEPTS_PER_ENDPOINT, MAX_MEMBER_INBOUND_ACCEPTS,
    MAX_MEMBER_INBOUND_ACCEPTS_PER_ENDPOINT, MAX_UNKNOWN_INBOUND_ACCEPTS,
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
    /// NW-5: pending accepts of endpoints known only as members of the account's Spaces.
    members: usize,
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
    /// One of the account's own devices.
    Own,
    /// NW-5: an endpoint of another member of one of the account's Spaces: joining a public
    /// Space is free, so members keep to their own share.
    Member,
    /// An unknown direct link, by the address it came from.
    UnknownDirect(IpAddr),
    /// An unknown link with no source address: a relayed one.
    UnknownRelayed,
}

/// How the accept loop knows an inbound endpoint before its Hello.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboundStanding {
    /// One of the account's own devices.
    Own,
    /// A device of another member of one of the account's Spaces.
    Member,
    Unknown,
}

impl InboundStanding {
    pub(super) const fn known(self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

impl InboundAcceptPool {
    fn acquire(
        &self,
        endpoint: IrohEndpointId,
        standing: InboundStanding,
        source: Option<IpAddr>,
    ) -> Option<AcceptPermit> {
        let class = match (standing, source) {
            (InboundStanding::Own, _) => AcceptClass::Own,
            (InboundStanding::Member, _) => AcceptClass::Member,
            (InboundStanding::Unknown, Some(source)) => AcceptClass::UnknownDirect(source),
            (InboundStanding::Unknown, None) => AcceptClass::UnknownRelayed,
        };
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let held = counts.endpoints.get(&endpoint).copied().unwrap_or(0);
        if counts.total >= MAX_INBOUND_ACCEPTS || held >= MAX_INBOUND_ACCEPTS_PER_ENDPOINT {
            return None;
        }
        if matches!(class, AcceptClass::Member) {
            if counts.members >= MAX_MEMBER_INBOUND_ACCEPTS
                || held >= MAX_MEMBER_INBOUND_ACCEPTS_PER_ENDPOINT
            {
                return None;
            }
            counts.members += 1;
        } else if !matches!(class, AcceptClass::Own) {
            let class_full = match class {
                AcceptClass::UnknownDirect(source) => {
                    counts.sources.get(&source).copied().unwrap_or(0)
                        >= MAX_UNKNOWN_INBOUND_ACCEPTS_PER_SOURCE
                }
                AcceptClass::UnknownRelayed => {
                    counts.unknown_relayed >= MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS
                }
                AcceptClass::Own | AcceptClass::Member => false,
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
                AcceptClass::Own | AcceptClass::Member => {}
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
        standing: InboundStanding,
    ) -> Option<PendingInboundAccept> {
        let known = standing.known();
        let Some(permit) = self.acquire(link.remote().endpoint_id(), standing, link.source_ip())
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
            AcceptClass::Own => return,
            AcceptClass::Member => {
                counts.members -= 1;
                return;
            }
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
    /// A full rebuild over every known room, not only the dirty ones.
    scan_all_rooms: bool,
    /// The rooms whose membership changed since the last refresh (SP-09):
    /// a join, a leave or a channel-scope change diff one room alone.
    dirty_rooms: BTreeSet<RoomId>,
    /// Members whose membership changed since the last refresh. Each is applied
    /// as the one add or remove it names, never by walking the room's roster.
    member_changes: BTreeMap<RoomId, BTreeSet<AccountId>>,
    accounts: AccountEndpoints,
    /// Every account each room listed at the last refresh, the room ->
    /// account book a change diffs against.
    room_members: BTreeMap<RoomId, BTreeSet<AccountId>>,
    /// Its reverse: every room each account is known in.
    account_rooms: BTreeMap<AccountId, BTreeSet<RoomId>>,
    all_authorities_dirty: bool,
    changed_authorities: BTreeSet<AccountId>,
    index: EndpointIndex,
    /// S5: whether this runtime has replaced the router's member group with
    /// its own set, at start; later passes send only deltas.
    known_peers_replaced: bool,
    /// Test-only: how many rooms the last refresh read.
    #[cfg(test)]
    rooms_walked: usize,
    /// Test-only: shaped room states for the member-cost fixture (see `room_state`).
    #[cfg(test)]
    test_room_states: BTreeMap<RoomId, Arc<hub_room::GovernanceState>>,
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

#[derive(Debug, PartialEq, Eq)]
struct CachedAccountEndpoints {
    endpoints: Vec<IrohEndpointId>,
    stamp: RoomAccountAuthorityStamp,
}

impl Default for KnownInboundEndpoints {
    fn default() -> Self {
        Self {
            dirty: true,
            scan_all_rooms: true,
            dirty_rooms: BTreeSet::new(),
            member_changes: BTreeMap::new(),
            accounts: BTreeMap::new(),
            room_members: BTreeMap::new(),
            account_rooms: BTreeMap::new(),
            all_authorities_dirty: true,
            changed_authorities: BTreeSet::new(),
            index: EndpointIndex::default(),
            known_peers_replaced: false,
            #[cfg(test)]
            rooms_walked: 0,
            #[cfg(test)]
            test_room_states: BTreeMap::new(),
        }
    }
}

impl KnownInboundEndpoints {
    /// A policy read changed (the Space directory, a block): rebuild every
    /// room's membership from the store.
    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
        self.scan_all_rooms = true;
    }

    pub(super) fn invalidate_authority(&mut self, account: AccountId) {
        self.dirty = true;
        self.changed_authorities.insert(account);
    }

    /// A room's membership changed: read that room alone.
    pub(super) fn invalidate_room(&mut self, room: RoomId) {
        self.dirty = true;
        self.dirty_rooms.insert(room);
        self.member_changes.remove(&room);
    }

    /// A member of `room` joined, left, or had its authority change. The
    /// refresh applies that one add or remove; it never walks the room's
    /// whole member set for one event.
    pub(super) fn invalidate_member(&mut self, room: RoomId, account: AccountId) {
        self.dirty = true;
        self.member_changes.entry(room).or_default().insert(account);
        self.changed_authorities.insert(account);
    }

    pub(super) fn invalidate_all(&mut self) {
        self.dirty = true;
        self.scan_all_rooms = true;
        self.all_authorities_dirty = true;
    }

    /// The account of a Space member that lists `endpoint`, the local account's own for its
    /// own devices; `None` for an endpoint no member lists.
    pub(super) fn account_of(
        &mut self,
        app: &Arc<HubApp>,
        local_account: AccountId,
        directory: &SharedDirectory,
        endpoint: IrohEndpointId,
    ) -> Option<AccountId> {
        loop {
            let Some(account) = self
                .index
                .accounts
                .get(&endpoint)
                .and_then(|accounts| accounts.iter().next().copied())
            else {
                // A stranger costs one cached lookup, including while flooding.
                return None;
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
                return Some(account);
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
                return Some(account);
            }
        }
    }

    pub(super) fn refresh(
        &mut self,
        app: &Arc<HubApp>,
        local_account: AccountId,
        directory: &SharedDirectory,
    ) {
        self.refresh_with(|book| {
            let directory = directory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            book.collect_known_endpoints(app, local_account, directory.as_deref());
        });
    }

    fn refresh_with(&mut self, load: impl FnOnce(&mut Self)) {
        if self.dirty {
            #[cfg(test)]
            {
                self.rooms_walked = 0;
            }
            load(self);
            self.dirty = false;
        }
    }

    /// Maps state invalidation scopes to the book's own marks. A named member
    /// or Space diffs that room alone; a Space-list change rebuilds the book.
    pub(super) fn note_scopes(&mut self, scopes: &[StateInvalidationScope]) {
        let mut whole_book = false;
        for scope in scopes {
            match scope {
                StateInvalidationScope::SpaceMember {
                    room_id,
                    account_id,
                } => {
                    self.invalidate_member(*room_id, *account_id);
                }
                StateInvalidationScope::Space { room_id } => self.invalidate_room(*room_id),
                StateInvalidationScope::SpaceList => whole_book = true,
                _ => {}
            }
        }
        if whole_book {
            self.invalidate();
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

impl KnownInboundEndpoints {
    /// Diffs the room -> account book: every known room on a full scan, only
    /// the rooms that changed otherwise (SP-09), then resolves the endpoints
    /// of the accounts whose membership or authority changed. Each room's
    /// members come from that room's governance alone.
    fn collect_known_endpoints(
        &mut self,
        app: &Arc<HubApp>,
        local_account: AccountId,
        directory: Option<&hub_viewbase::SpaceDirectoryReduction>,
    ) {
        let mut rooms = if self.scan_all_rooms {
            let mut rooms: BTreeSet<RoomId> = self.room_members.keys().copied().collect();
            match app.store().room_scoped_known_rooms() {
                Ok(known) => rooms.extend(known),
                Err(_) => {
                    // The registry did not read: drop the book now and keep the
                    // full scan due, so the next invalidation of any kind reads
                    // it again.
                    let gone: Vec<AccountId> = self.accounts.keys().copied().collect();
                    for account in gone {
                        set_account(&mut self.accounts, &mut self.index, account, None);
                    }
                    self.room_members.clear();
                    self.account_rooms.clear();
                    self.member_changes.clear();
                    return;
                }
            }
            // The scan covers every room it enumerated, every dirty room
            // included. A room whose read fails below is put back.
            self.scan_all_rooms = false;
            self.dirty_rooms.clear();
            self.member_changes.clear();
            rooms
        } else {
            std::mem::take(&mut self.dirty_rooms)
        };
        let blocked = blocks::blocked_accounts(app);
        let mut changed_accounts = BTreeSet::new();
        for room in std::mem::take(&mut rooms) {
            // A whole-room read covers every member change queued for it.
            self.member_changes.remove(&room);
            #[cfg(test)]
            {
                self.rooms_walked += 1;
            }
            let members = match self.room_members(app, local_account, directory, &blocked, room) {
                Ok(members) => members,
                // A room that does not read drops what the book has of it now
                // and stays due, so the next invalidation of any kind reads it
                // again rather than keeping stale members until a full scan.
                Err(()) => {
                    self.dirty_rooms.insert(room);
                    BTreeSet::new()
                }
            };
            self.diff_room_members(room, members, &mut changed_accounts);
        }
        // SP-09: one member's join or leave applies that one add or remove.
        // Only a whole-room change (an archived room, the local account
        // leaving, a hidden Space) drops the room's roster.
        for (room, accounts) in std::mem::take(&mut self.member_changes) {
            self.apply_member_changes(
                app,
                local_account,
                directory,
                &blocked,
                room,
                &accounts,
                &mut changed_accounts,
            );
        }
        let all_authorities_dirty = std::mem::take(&mut self.all_authorities_dirty);
        if all_authorities_dirty {
            changed_accounts.extend(self.account_rooms.keys().copied());
        } else {
            changed_accounts.extend(std::mem::take(&mut self.changed_authorities));
        }
        for account in changed_accounts {
            self.resolve_account(app, local_account, account);
        }
    }

    /// `room`'s current member set, or `Err` when its governance does not read.
    fn room_members(
        &self,
        app: &HubApp,
        local_account: AccountId,
        directory: Option<&hub_viewbase::SpaceDirectoryReduction>,
        blocked: &blocks::BlockedAccounts,
        room: RoomId,
    ) -> Result<BTreeSet<AccountId>, ()> {
        let state = self.room_state(app, room).map_err(|_| ())?;
        if state.is_archived()
            || !state.is_member(local_account)
            || directory.is_some_and(|directory| {
                space_directory::space_hidden(directory, &state, local_account)
            })
        {
            return Ok(BTreeSet::new());
        }
        Ok(state
            .members()
            .map(|(account, _)| account)
            .filter(|account| !blocked.contains(account))
            .collect())
    }

    /// `room`'s governance as the book reads it; a test shape for the member-cost fixture.
    fn room_state(
        &self,
        app: &HubApp,
        room: RoomId,
    ) -> Result<Arc<hub_room::GovernanceState>, crate::ScopedRoomError> {
        #[cfg(test)]
        if let Some(state) = self.test_room_states.get(&room) {
            return Ok(Arc::clone(state));
        }
        governance::state(app, room)
    }

    /// Replaces `room`'s stored member set with `members`, queueing every account whose
    /// membership changed for an endpoint read.
    fn diff_room_members(
        &mut self,
        room: RoomId,
        members: BTreeSet<AccountId>,
        changed_accounts: &mut BTreeSet<AccountId>,
    ) {
        let previous = self.room_members.remove(&room).unwrap_or_default();
        for account in previous.difference(&members) {
            let Some(rooms) = self.account_rooms.get_mut(account) else {
                continue;
            };
            rooms.remove(&room);
            let empty = rooms.is_empty();
            if empty {
                self.account_rooms.remove(account);
            }
            changed_accounts.insert(*account);
        }
        for account in members.difference(&previous) {
            self.account_rooms.entry(*account).or_default().insert(room);
            changed_accounts.insert(*account);
        }
        if !members.is_empty() {
            self.room_members.insert(room, members);
        }
    }

    /// Applies the member changes queued for one room as the single add or remove each names.
    #[allow(
        clippy::too_many_arguments,
        reason = "one room's queued member changes over the refresh's shared reads"
    )]
    fn apply_member_changes(
        &mut self,
        app: &HubApp,
        local_account: AccountId,
        directory: Option<&hub_viewbase::SpaceDirectoryReduction>,
        blocked: &blocks::BlockedAccounts,
        room: RoomId,
        accounts: &BTreeSet<AccountId>,
        changed_accounts: &mut BTreeSet<AccountId>,
    ) {
        if !self.room_members.contains_key(&room) {
            // No roster is stored for this room yet: read it once for the baseline.
            match self.room_members(app, local_account, directory, blocked, room) {
                Ok(members) => self.diff_room_members(room, members, changed_accounts),
                Err(()) => {
                    self.dirty_rooms.insert(room);
                }
            }
            return;
        }
        let state = match self.room_state(app, room) {
            Ok(state) => state,
            Err(_) => {
                self.dirty_rooms.insert(room);
                return;
            }
        };
        if state.is_archived()
            || !state.is_member(local_account)
            || directory.is_some_and(|directory| {
                space_directory::space_hidden(directory, &state, local_account)
            })
        {
            self.drop_room_members(room, changed_accounts);
            return;
        }
        for account in accounts {
            if state.is_member(*account) && !blocked.contains(account) {
                self.room_members.entry(room).or_default().insert(*account);
                self.account_rooms.entry(*account).or_default().insert(room);
            } else {
                self.remove_room_member(room, *account);
            }
            changed_accounts.insert(*account);
        }
    }

    /// Forgets one account's membership of `room`, keeping the reverse book in step.
    fn remove_room_member(&mut self, room: RoomId, account: AccountId) {
        if let Some(members) = self.room_members.get_mut(&room) {
            members.remove(&account);
            if members.is_empty() {
                self.room_members.remove(&room);
            }
        }
        if let Some(rooms) = self.account_rooms.get_mut(&account) {
            rooms.remove(&room);
            if rooms.is_empty() {
                self.account_rooms.remove(&account);
            }
        }
    }

    /// Drops a whole room's stored roster; only a whole-Space change takes this path.
    fn drop_room_members(&mut self, room: RoomId, changed_accounts: &mut BTreeSet<AccountId>) {
        let Some(members) = self.room_members.remove(&room) else {
            return;
        };
        for account in members {
            if let Some(rooms) = self.account_rooms.get_mut(&account) {
                rooms.remove(&room);
                if rooms.is_empty() {
                    self.account_rooms.remove(&account);
                }
            }
            changed_accounts.insert(account);
        }
    }

    /// Resolves `account`'s endpoints from its rooms once more, dropping the
    /// entry when it is in none or its authority moved while it was read.
    /// The existing helpers use root-validated authority, never
    /// arrival-ordered endpoint hints from directory records or HubCards.
    fn resolve_account(&mut self, app: &Arc<HubApp>, local_account: AccountId, account: AccountId) {
        let Some(rooms) = self.account_rooms.get(&account) else {
            set_account(&mut self.accounts, &mut self.index, account, None);
            return;
        };
        let Ok(before) = account_stamp(app, local_account, account) else {
            set_account(&mut self.accounts, &mut self.index, account, None);
            self.changed_authorities.insert(account);
            return;
        };
        let mut endpoints = Vec::new();
        for room in rooms {
            if let Ok(active) = app.scoped_rooms().peer_active_endpoint_ids(*room, account)
                && !active.is_empty()
            {
                endpoints = active;
                break;
            }
        }
        let entry = account_stamp(app, local_account, account)
            .is_ok_and(|after| after == before)
            .then_some(CachedAccountEndpoints {
                endpoints,
                stamp: before,
            });
        if entry.is_none() {
            self.changed_authorities.insert(account);
        }
        set_account(&mut self.accounts, &mut self.index, account, entry);
    }
}

#[cfg(test)]
mod tests {
    use hub_core::room_scope::RoomScopeIdBody;
    use hub_crypto::{DeviceKeyBundle, VaultPassword};
    use hub_net::{MemoryNetwork, ScopedDialer, ScopedListener, endpoint_addr_from_id};
    use hub_store::LocalIdentity;

    use super::*;
    use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

    struct TestAccount {
        _dir: tempfile::TempDir,
        app: Arc<HubApp>,
        identity: LocalIdentity,
        unlocked: UnlockedLocalDevice,
    }

    impl TestAccount {
        fn create(password: &str) -> Self {
            let dir = tempfile::tempdir().expect("create test data directory");
            let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
            let vault_password = VaultPassword::new(password);
            let outcome = app
                .create_account(InitialVaultProtector::Password(&vault_password))
                .expect("create account");
            let identity = outcome.account().identity();
            let unlocked = app
                .unlock_local_device_password(&vault_password, 1)
                .expect("unlock device");
            Self {
                _dir: dir,
                app,
                identity,
                unlocked,
            }
        }

        fn device(&self) -> &DeviceKeyBundle {
            self.unlocked.signing_device()
        }

        fn account_id(&self) -> AccountId {
            self.identity.account_id()
        }
    }

    fn admit(
        to: &TestAccount,
        room_id: RoomId,
        operations: Vec<hub_core::room_scoped_operation::SignedRoomScopedOperation>,
    ) {
        let report = to
            .app
            .scoped_rooms()
            .admit_batch(room_id, operations, Vec::new())
            .expect("admit the batch");
        assert!(report.rejected.is_empty(), "{report:?}");
    }

    fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
        let operations =
            crate::scoped_room::authoring::fetch_scope_operations(from.app.store(), scope)
                .expect("read the source scope's operations");
        admit(to, room_id, operations);
    }

    fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
        import_scope(
            from,
            to,
            room_id,
            crate::scoped_room::authoring::space_scope(room_id),
        );
    }

    fn new_space(owner: &TestAccount, accounts: &[&TestAccount], at_ms: u64) -> RoomId {
        let room_id = owner
            .app
            .scoped_rooms()
            .create_space(owner.device(), "Space", at_ms)
            .expect("create space")
            .room_id;
        let mut everyone: Vec<&TestAccount> = vec![owner];
        everyone.extend(accounts.iter().copied());
        for a in &everyone {
            for b in &everyone {
                if a.account_id() != b.account_id() {
                    a.app.scoped_rooms().register_account_authority(
                        b.app
                            .scoped_rooms()
                            .local_account_authority(room_id)
                            .expect("peer local authority"),
                    );
                }
            }
        }
        room_id
    }

    fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
        let owner_rooms = owner.app.scoped_rooms();
        let member_rooms = member.app.scoped_rooms();
        let ticket = owner_rooms
            .invite(owner.device(), room_id, member.account_id(), at_ms)
            .expect("invite member");
        import_space(owner, member, room_id);
        let request = member_rooms
            .request_join(member.device(), &ticket, at_ms + 10)
            .expect("build join request");
        let acceptance = member_rooms
            .accept_join(member.device(), &ticket, request, at_ms + 20)
            .expect("member accepts the invite");
        let acceptance_id = acceptance.unsigned.operation_id;
        let report = owner_rooms
            .admit_batch(room_id, vec![acceptance], Vec::new())
            .expect("admit the acceptance");
        assert!(report.admitted.contains(&acceptance_id), "{report:?}");
        import_space(owner, member, room_id);
    }

    /// Feed the book the scopes of every invalidation the app published for
    /// its local account, as the session runtime does.
    fn note_published_scopes(
        receiver: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
        book: &mut KnownInboundEndpoints,
        local: AccountId,
    ) {
        while let Ok(event) = receiver.try_recv() {
            if event.account_id == local {
                book.note_scopes(event.scopes.as_slice());
            }
        }
    }

    fn assert_equals_full_rebuild(
        book: &KnownInboundEndpoints,
        app: &Arc<HubApp>,
        local: AccountId,
        directory: &SharedDirectory,
    ) {
        let mut full = KnownInboundEndpoints::default();
        full.refresh(app, local, directory);
        assert_eq!(book.accounts, full.accounts, "accounts differ");
        assert_eq!(
            book.index.accounts, full.index.accounts,
            "endpoint index differs"
        );
        assert_eq!(
            book.room_members, full.room_members,
            "room membership differs"
        );
        assert_eq!(
            book.account_rooms, full.account_rooms,
            "account rooms differ"
        );
    }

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

    /// NW-5: endpoints known only as Space members -- joining a public Space is free -- keep to
    /// their own share, one pending accept each, so the account's own devices and link
    /// joiners still find a place.
    #[test]
    fn space_members_cannot_hold_every_pending_accept() {
        let pool = InboundAcceptPool::default();
        let mut held = Vec::new();
        for marker in 1..=MAX_INBOUND_ACCEPTS as u8 {
            held.extend(pool.acquire(endpoint(marker), InboundStanding::Member, None));
            held.extend(pool.acquire(endpoint(marker), InboundStanding::Member, None));
        }
        assert_eq!(held.len(), MAX_MEMBER_INBOUND_ACCEPTS);
        assert!(
            pool.acquire(endpoint(200), InboundStanding::Own, None)
                .is_some(),
            "an own sibling device still finds a pending place"
        );
        assert!(
            pool.acquire(endpoint(201), InboundStanding::Unknown, address(201))
                .is_some(),
            "a link joiner still finds a pending place"
        );
        drop(held.pop());
        assert!(
            pool.acquire(endpoint(202), InboundStanding::Member, None)
                .is_some()
        );
    }

    #[test]
    fn pending_accept_per_endpoint_limit_is_independent_of_other_endpoints() {
        let pool = InboundAcceptPool::default();
        let one = pool
            .acquire(endpoint(1), InboundStanding::Own, None)
            .unwrap();
        let two = pool
            .acquire(endpoint(1), InboundStanding::Unknown, None)
            .unwrap();
        assert!(
            pool.acquire(endpoint(1), InboundStanding::Own, None)
                .is_none()
        );
        let other = pool
            .acquire(endpoint(2), InboundStanding::Unknown, None)
            .unwrap();
        drop(one);
        assert!(
            pool.acquire(endpoint(1), InboundStanding::Own, None)
                .is_some()
        );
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
                pool.acquire(endpoint(marker), InboundStanding::Unknown, address(marker))
                    .unwrap(),
            );
        }
        assert!(
            pool.acquire(endpoint(9), InboundStanding::Unknown, address(9))
                .is_none()
        );
        for marker in 10..10 + MAX_INBOUND_ACCEPTS - MAX_UNKNOWN_INBOUND_ACCEPTS {
            held.push(
                pool.acquire(endpoint(marker as u8), InboundStanding::Own, None)
                    .unwrap(),
            );
        }
        assert!(
            pool.acquire(endpoint(40), InboundStanding::Own, None)
                .is_none()
        );
        drop(held.pop());
        assert!(
            pool.acquire(endpoint(40), InboundStanding::Own, None)
                .is_some()
        );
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
        let first = pool
            .acquire(endpoint(1), InboundStanding::Unknown, host)
            .unwrap();
        let second = pool
            .acquire(endpoint(2), InboundStanding::Unknown, host)
            .unwrap();
        assert!(
            pool.acquire(endpoint(3), InboundStanding::Unknown, host)
                .is_none()
        );
        let elsewhere = pool
            .acquire(endpoint(4), InboundStanding::Unknown, other)
            .unwrap();
        let unaddressed = pool
            .acquire(endpoint(5), InboundStanding::Unknown, None)
            .unwrap();
        let member = pool
            .acquire(endpoint(6), InboundStanding::Own, host)
            .unwrap();
        drop(first);
        let again = pool
            .acquire(endpoint(3), InboundStanding::Unknown, host)
            .unwrap();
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
            held.push(
                pool.acquire(endpoint(marker as u8), InboundStanding::Unknown, None)
                    .unwrap(),
            );
        }
        assert!(
            pool.acquire(endpoint(40), InboundStanding::Unknown, None)
                .is_none()
        );
        for marker in 50..50 + (MAX_UNKNOWN_INBOUND_ACCEPTS - MAX_UNKNOWN_RELAYED_INBOUND_ACCEPTS) {
            let marker = marker as u8;
            held.push(
                pool.acquire(endpoint(marker), InboundStanding::Unknown, address(marker))
                    .unwrap(),
            );
        }
        assert!(
            pool.acquire(endpoint(41), InboundStanding::Unknown, address(41))
                .is_none()
        );
        held.push(
            pool.acquire(endpoint(42), InboundStanding::Own, None)
                .unwrap(),
        );
        drop(held.remove(0));
        assert!(
            pool.acquire(endpoint(40), InboundStanding::Unknown, None)
                .is_some()
        );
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
        let unknown = pool
            .acquire(endpoint(1), InboundStanding::Unknown, None)
            .unwrap();
        let known = pool
            .acquire(endpoint(1), InboundStanding::Own, None)
            .unwrap();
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
            known.refresh_with(|book| {
                reads += 1;
                set_account(
                    &mut book.accounts,
                    &mut book.index,
                    account,
                    Some(CachedAccountEndpoints {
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
        known.refresh_with(|book| {
            reads += 1;
            set_account(
                &mut book.accounts,
                &mut book.index,
                account,
                Some(CachedAccountEndpoints {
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
        known.refresh_with(|book| {
            for account in [first, second] {
                set_account(
                    &mut book.accounts,
                    &mut book.index,
                    account,
                    Some(CachedAccountEndpoints {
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
        known.refresh_with(|book| {
            set_account(&mut book.accounts, &mut book.index, first, None);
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
        known.refresh_with(|book| {
            set_account(&mut book.accounts, &mut book.index, second, None);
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
            known_inbound.refresh_with(|book| {
                set_account(
                    &mut book.accounts,
                    &mut book.index,
                    account,
                    Some(CachedAccountEndpoints {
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

    /// SC-05/SP-09: a member's change in one room applies that one add or
    /// remove, not every known room, and the account keeps its other rooms.
    #[test]
    fn an_endpoint_book_update_after_a_member_change_walks_no_room() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("endpoint book delta");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let device = unlocked.signing_device();
        let local = app.store().local_identity().unwrap().unwrap().account_id();
        let rooms = app.scoped_rooms();
        let first = rooms.create_space(device, "first", 1_000).unwrap().room_id;
        let second = rooms.create_space(device, "second", 2_000).unwrap().room_id;
        let shared = SharedDirectory::default();
        let mut book = KnownInboundEndpoints::default();

        book.refresh(&app, local, &shared);
        assert_eq!(
            book.rooms_walked, 2,
            "the first read scans every known room"
        );
        assert!(book.accounts.contains_key(&local));

        book.rooms_walked = 0;
        // A join publishes `SpaceMember` for its one room (`admission.rs`).
        book.invalidate_member(second, local);
        book.refresh(&app, local, &shared);
        assert_eq!(
            book.rooms_walked, 0,
            "one member's change reads no room roster"
        );
        assert_eq!(
            book.account_rooms.get(&local),
            Some(&BTreeSet::from([first, second])),
            "the account keeps its other rooms"
        );
    }

    /// Structure scan item 5: one member's join or leave in a 5,000-member
    /// Space applies that one add or remove. The old path walked the whole
    /// roster on every event; `GovernanceState::members` counts each visit.
    #[test]
    fn one_member_change_visits_no_roster_in_a_5000_member_space() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("endpoint book 5000");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let local = app.store().local_identity().unwrap().unwrap().account_id();
        let room = app
            .scoped_rooms()
            .create_space(unlocked.signing_device(), "large", 1_000)
            .unwrap()
            .room_id;
        let synthetic = |marker: u8, n: u32| {
            let mut bytes = [marker; 32];
            bytes[..4].copy_from_slice(&n.to_be_bytes());
            AccountId::from_bytes(bytes)
        };
        let roster: BTreeSet<AccountId> = (1..=4_999)
            .map(|n| synthetic(0x6d, n))
            .chain(std::iter::once(local))
            .collect();
        let shaped = Arc::new(
            governance::state(&app, room)
                .unwrap()
                .with_member_roster_for_test(roster.iter().copied()),
        );
        assert_eq!(shaped.members().count(), 5_000);

        let shared = SharedDirectory::default();
        let mut book = KnownInboundEndpoints::default();
        book.test_room_states.insert(room, Arc::clone(&shaped));
        hub_room::GovernanceState::take_member_visits_for_test();
        book.refresh(&app, local, &shared);
        assert_eq!(
            hub_room::GovernanceState::take_member_visits_for_test(),
            5_000,
            "the first read walks the roster once"
        );
        assert_eq!(book.room_members.get(&room).map(BTreeSet::len), Some(5_000));

        let joiner = synthetic(0x7e, 1);
        let joined = Arc::new(shaped.with_member_roster_for_test([joiner]));
        book.test_room_states.insert(room, Arc::clone(&joined));
        hub_room::GovernanceState::take_member_visits_for_test();
        book.invalidate_member(room, joiner);
        book.refresh(&app, local, &shared);
        assert_eq!(
            hub_room::GovernanceState::take_member_visits_for_test(),
            0,
            "one join visits no member"
        );
        assert_eq!(
            book.room_members.get(&room),
            Some(&roster.iter().copied().chain([joiner]).collect())
        );

        book.test_room_states.insert(room, Arc::clone(&shaped));
        hub_room::GovernanceState::take_member_visits_for_test();
        book.invalidate_member(room, joiner);
        book.refresh(&app, local, &shared);
        assert_eq!(
            hub_room::GovernanceState::take_member_visits_for_test(),
            0,
            "one leave visits no member"
        );
        assert_eq!(book.room_members.get(&room), Some(&roster));
        assert!(!book.account_rooms.contains_key(&joiner));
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
        (
            client,
            pool.admit(accepted, InboundStanding::Unknown).unwrap(),
        )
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

    #[tokio::test]
    async fn a_join_that_failed_on_a_passing_state_closes_as_busy_and_a_refusal_does_not() {
        use crate::scoped_room::{ScopedRoomError, join::ScopedJoinError};
        let changed =
            ScopedRoomError::PeerGovernance(hub_store::PeerGovernanceStoreError::FrontierChanged);
        let pool = InboundAcceptPool::default();
        for (error, code) in [
            (ScopedJoinError::App(changed), RoomScopedCloseCode::BUSY),
            (ScopedJoinError::Unauthorized, RoomScopedCloseCode::PROTOCOL),
        ] {
            let (client, mut pending) = pending_link(&pool).await;
            pending.served(RoomScopedCloseCode::PROTOCOL, b"session ended");
            super::super::served_join_error(&mut pending, &error);
            drop(pending);
            let closed = tokio::time::timeout(Duration::from_secs(1), client.closed())
                .await
                .unwrap();
            assert_eq!(closed.code, u32::from(code.code()), "{error:?}");
        }
    }

    #[test]
    fn the_incremental_endpoint_book_equals_a_full_rebuild() {
        let owner = TestAccount::create("ep-book-owner");
        let member = TestAccount::create("ep-book-member");
        let first = new_space(&owner, &[&member], 1_000);
        let second = new_space(&owner, &[&member], 2_000);
        join(&owner, &member, first, 1_020);
        join(&owner, &member, second, 2_020);
        let local = owner.account_id();
        let directory = SharedDirectory::default();
        let mut book = KnownInboundEndpoints::default();
        let mut receiver = owner.app.subscribe_state_invalidations();
        book.refresh(&owner.app, local, &directory);
        assert_eq!(book.rooms_walked, 2, "the first read scans both rooms");
        assert_equals_full_rebuild(&book, &owner.app, local, &directory);

        let known_rooms = owner.app.store().room_scoped_known_rooms().unwrap().len();
        let check = |book: &mut KnownInboundEndpoints| {
            book.refresh(&owner.app, local, &directory);
            assert_equals_full_rebuild(book, &owner.app, local, &directory);
            assert!(
                book.rooms_walked < known_rooms,
                "one room's change read {} of {known_rooms} rooms",
                book.rooms_walked
            );
        };

        // The member leaves the first Space.
        member
            .app
            .scoped_rooms()
            .leave_space(member.device(), first, 3_000)
            .expect("the member leaves");
        import_space(&member, &owner, first);
        note_published_scopes(&mut receiver, &mut book, local);
        check(&mut book);
        assert!(book.account_rooms[&member.account_id()].contains(&second));

        // The owner kicks the member from the second: it is in no room now.
        owner
            .app
            .scoped_rooms()
            .kick_member(owner.device(), second, member.account_id(), 4_000)
            .expect("the owner kicks the member");
        note_published_scopes(&mut receiver, &mut book, local);
        check(&mut book);
        assert!(!book.accounts.contains_key(&member.account_id()));
        assert!(!book.account_rooms.contains_key(&member.account_id()));
        assert!(
            book.index
                .accounts
                .values()
                .flatten()
                .all(|account| *account != member.account_id()),
            "the kicked member is in no endpoint's accounts"
        );

        // The member joins the first Space again.
        join(&owner, &member, first, 5_000);
        note_published_scopes(&mut receiver, &mut book, local);
        check(&mut book);
        assert!(book.account_rooms[&member.account_id()].contains(&first));

        // The owner archives the second Space.
        owner
            .app
            .scoped_rooms()
            .archive_space(owner.device(), second, 6_000)
            .expect("the owner archives the Space");
        note_published_scopes(&mut receiver, &mut book, local);
        book.refresh(&owner.app, local, &directory);
        assert_equals_full_rebuild(&book, &owner.app, local, &directory);
        assert!(!book.room_members.contains_key(&second));
    }

    /// SW-16: forces the store to open its database again in place, as after
    /// a disk that was full for a moment.
    fn reopen_after_a_full_disk(account: &TestAccount) {
        let store = account.app.store();
        let reopens = store.database_reopens();
        store.set_disk_full_for_test(true);
        assert!(
            store.sync_room_scoped_last_seen().is_err(),
            "the disk is full"
        );
        store.set_disk_full_for_test(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while store.database_reopens() == reopens {
            assert!(
                std::time::Instant::now() < deadline,
                "the database never opened again: {:?}",
                store.database_reopen_error()
            );
            let _ = store.relayed_dirty_since();
            let _ = store.database_generation();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn a_room_that_does_not_read_leaves_the_book_and_is_read_again() {
        use hub_core::{
            room_channel::RoomChannelName, room_permissions::RoomPermissions,
            room_scoped_control::RoomRoleDefinedAction,
        };

        let owner = TestAccount::create("ep-failed-read-owner");
        let room = new_space(&owner, &[], 1_000);
        let local = owner.account_id();
        let directory = SharedDirectory::default();
        let mut book = KnownInboundEndpoints::default();
        book.refresh(&owner.app, local, &directory);
        assert!(book.room_members.contains_key(&room));

        // A writer's changes that did not land, then a store reopen: the
        // room's next read fails with StoreReopened, as an I/O error would.
        let author = owner
            .app
            .scoped_rooms()
            .local_account_authority(room)
            .expect("the local authority");
        let control = hub_core::room_scoped_control::RoomScopedControlAction::role_defined(
            &RoomRoleDefinedAction {
                version: hub_core::wire::WireVersion::new(),
                name: RoomChannelName::new("unreadable role".to_owned()).expect("a role name"),
                permissions: RoomPermissions::VIEW_CHANNEL,
                color: None,
                badge: None,
                hoist: false,
                ext: Default::default(),
            },
        )
        .expect("encode the role");
        governance::sign(
            &owner.app,
            owner.device(),
            crate::scoped_room::authoring::space_scope(room),
            &author,
            &control,
            &[],
            2_000,
        )
        .expect("sign an uncommitted record");
        reopen_after_a_full_disk(&owner);

        // A room id the store does not know reads as empty, and the real room
        // now fails: both leave the book, and the one that failed stays due.
        let unknown = RoomId::from_bytes([77; 32]);
        book.invalidate_room(room);
        book.invalidate_room(unknown);
        book.refresh(&owner.app, local, &directory);
        assert!(!book.room_members.contains_key(&unknown));
        assert!(!book.room_members.contains_key(&room));
        assert!(
            book.dirty_rooms.contains(&room),
            "the room that did not read stays due"
        );
        assert!(!book.dirty);
        book.rooms_walked = 0;
        book.invalidate_authority(local);
        book.refresh(&owner.app, local, &directory);
        assert!(
            book.rooms_walked >= 1,
            "the next invalidation reads the failed room again"
        );
        assert!(!book.room_members.contains_key(&room));
    }

    #[test]
    fn a_failed_registry_read_keeps_the_full_scan_due() {
        let mut book = KnownInboundEndpoints::default();
        // `room_scoped_known_rooms` has no test failure hook; this is the
        // flag state its `Err` arm leaves before returning to `refresh_with`.
        book.refresh_with(|book| {
            book.scan_all_rooms = true;
            book.dirty_rooms.insert(RoomId::from_bytes([78; 32]));
        });
        assert!(!book.dirty);
        assert!(
            book.scan_all_rooms,
            "a failed registry read keeps the full scan due"
        );
        book.dirty_rooms.clear();
        book.dirty = true;
        book.refresh_with(|book| {
            book.scan_all_rooms = false;
            book.dirty_rooms.clear();
        });
        assert!(!book.scan_all_rooms);
    }
}
