//! Metadata-only account authority discovery and event-fenced bundle exposure.
//! One owner runs bounded accepted jobs. Sends only consume complete results.
use super::{
    ScopedRoomError, governance,
    key_bundle::{self, AccountRevocationExposure},
};
use crate::HubApp;
use hub_core::ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId};
use hub_room::{AcceptedRoomAccountAuthority, GovernanceState};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
};

const PAGE: usize = 64;

/// How many changed members a send captures on its own path when a bundle
/// line's exposure waits only for them ([`Sources::capture_now`]); more wait
/// for the sweep's source pass.
const INLINE_CAPTURE: usize = 8;

/// How many recent authority changes the journal keeps by name.
const JOURNAL_EVENTS: usize = 1024;

/// Every account authority change, numbered. The newest
/// [`JOURNAL_EVENTS`] keep their account; older ones only raise `floor`.
#[derive(Default)]
pub(super) struct AuthorityJournal(Mutex<Journal>);

#[derive(Default)]
struct Journal {
    /// The newest revision handed out.
    revision: u64,
    /// The kept events, oldest first.
    events: VecDeque<(u64, AccountId)>,
    /// Each account's newest revision, for exactly the accounts whose newest
    /// event is still in `events`: the map never outgrows the window.
    latest: BTreeMap<AccountId, u64>,
    /// The newest revision dropped from the window; every account without a
    /// `latest` entry reads as changed at it.
    floor: u64,
}

impl AuthorityJournal {
    pub(super) fn publish(&self, account: AccountId) {
        let mut journal = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        journal.revision = journal
            .revision
            .checked_add(1)
            .expect("authority revision exhausted");
        let revision = journal.revision;
        journal.events.push_back((revision, account));
        journal.latest.insert(account, revision);
        while journal.events.len() > JOURNAL_EVENTS {
            let Some((dropped, account)) = journal.events.pop_front() else {
                break;
            };
            // Only an account's newest event names it in `latest`.
            if journal.latest.get(&account) == Some(&dropped) {
                journal.latest.remove(&account);
            }
            journal.floor = dropped;
        }
    }
    pub(super) fn revision(&self) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revision
    }
    /// A revision that changes whenever `account`'s authority changes: its
    /// newest event's, or, once that event left the window, the floor. The
    /// floor only grows and is at least every dropped event, so a later
    /// change never reads equal to a value captured before it; eviction can
    /// only cost a cached source a refetch.
    fn account_revision(&self, account: AccountId) -> u64 {
        let journal = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        journal
            .latest
            .get(&account)
            .copied()
            .unwrap_or(journal.floor)
    }
    fn page(&self, after: u64) -> Option<(u64, Vec<(u64, AccountId)>)> {
        let journal = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if journal
            .events
            .front()
            .is_some_and(|(first, _)| after.saturating_add(1) < *first)
        {
            return None;
        }
        Some((
            journal.revision,
            journal
                .events
                .iter()
                .filter(|(revision, _)| *revision > after)
                .take(PAGE)
                .copied()
                .collect(),
        ))
    }
}

struct Source {
    incarnation: RoomOperationId,
    authority: Option<Arc<AcceptedRoomAccountAuthority>>,
    revision: u64,
}
#[derive(Default)]
struct Epoch {
    channel: Option<RoomChannelId>,
    original: Option<RoomOperationId>,
    dirty: BTreeSet<AccountId>,
    pending: BTreeSet<AccountId>,
    reached: BTreeMap<AccountId, AccountRevocationExposure>,
    checked: BTreeMap<AccountId, hub_core::manifest_authority::ManifestAuthorityCommitment>,
}
struct Room {
    basis: Arc<GovernanceState>,
    cursor: Option<AccountId>,
    complete: bool,
    revision: u64,
    pass_revision: u64,
    sources: BTreeMap<AccountId, Source>,
    revoked: BTreeSet<AccountId>,
    unavailable: BTreeSet<AccountId>,
    epochs: BTreeMap<ChannelKeyEpochId, Epoch>,
    ticket: u64,
    accepted: Option<u64>,
    seal_generation: u64,
    pruning: bool,
    prune_cursor: Option<AccountId>,
    /// Members whose incarnation changed since a complete pass -- a join or
    /// a rejoin -- with the incarnation to capture: a few such changes are
    /// captured by account, never by a new full pass.
    changed: BTreeMap<AccountId, RoomOperationId>,
}
#[derive(Default)]
pub(super) struct Sources {
    rooms: Mutex<BTreeMap<RoomId, Room>>,
    wakes: Mutex<BTreeMap<RoomId, Arc<tokio::sync::Notify>>>,
}

#[derive(Clone)]
enum Work {
    Discover {
        accounts: Vec<(AccountId, RoomOperationId)>,
        next: Option<AccountId>,
        last: bool,
        resync: bool,
    },
    Changes {
        accounts: Vec<(AccountId, RoomOperationId)>,
        through: u64,
    },
    Epoch {
        epoch: ChannelKeyEpochId,
        channel: RoomChannelId,
        accounts: Vec<AccountId>,
    },
    Prune {
        accounts: Vec<AccountId>,
        last: bool,
    },
}
#[derive(Clone)]
pub(super) struct Job {
    room: RoomId,
    basis: Arc<GovernanceState>,
    revision: u64,
    ticket: u64,
    work: Work,
}
#[cfg(test)]
impl Job {
    pub(super) fn bounded_items(&self) -> usize {
        match &self.work {
            Work::Discover { accounts, .. } | Work::Changes { accounts, .. } => accounts.len(),
            Work::Epoch { accounts, .. } | Work::Prune { accounts, .. } => accounts.len(),
        }
    }
}

impl Sources {
    pub(super) fn wake(&self, room: RoomId) -> Arc<tokio::sync::Notify> {
        self.wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(room)
            .or_insert_with(|| Arc::new(tokio::sync::Notify::new()))
            .clone()
    }
    fn sync_basis(
        room: &mut Room,
        state: Arc<GovernanceState>,
        revision: u64,
        seal_generation: u64,
    ) {
        if !room.basis.same_membership_sources(&state) {
            // A complete pass followed by a few membership changes captures
            // just those accounts; anything larger starts a new pass.
            let few = (room.complete && !room.pruning)
                .then(|| state.membership_source_changes(&room.basis, PAGE))
                .flatten();
            if let Some(changes) = few {
                for (account, incarnation) in changes {
                    match incarnation {
                        Some(incarnation) => {
                            room.changed.insert(account, incarnation);
                        }
                        None => {
                            room.changed.remove(&account);
                            room.sources.remove(&account);
                            room.revoked.remove(&account);
                            room.unavailable.remove(&account);
                            for epoch in room.epochs.values_mut() {
                                epoch.dirty.remove(&account);
                                epoch.pending.remove(&account);
                                epoch.reached.remove(&account);
                                epoch.checked.remove(&account);
                            }
                        }
                    }
                }
            } else {
                room.cursor = None;
                room.complete = false;
                room.pass_revision = revision;
                room.pruning = false;
                room.prune_cursor = None;
                room.changed.clear();
            }
        }
        room.basis = state;
        if room.seal_generation != seal_generation {
            room.seal_generation = seal_generation;
            for epoch in room.epochs.values_mut() {
                epoch.dirty.append(&mut epoch.pending);
            }
        }
    }
    pub(super) fn note_epoch(
        &self,
        app: &HubApp,
        state: Arc<GovernanceState>,
        channel: RoomChannelId,
        epoch: ChannelKeyEpochId,
        original: RoomOperationId,
    ) {
        let revision = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let seal = app.scoped_room_runtime.seal_generation(state.room_id());
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.entry(state.room_id()).or_insert_with(|| Room {
            basis: Arc::clone(&state),
            cursor: None,
            complete: false,
            revision,
            pass_revision: revision,
            sources: BTreeMap::new(),
            revoked: BTreeSet::new(),
            unavailable: BTreeSet::new(),
            epochs: BTreeMap::new(),
            ticket: 0,
            accepted: None,
            seal_generation: seal,
            pruning: false,
            prune_cursor: None,
            changed: BTreeMap::new(),
        });
        let members_changed = !room.basis.same_membership_sources(&state);
        let seal_changed = room.seal_generation != seal;
        Self::sync_basis(room, Arc::clone(&state), revision, seal);
        let fresh_epoch = room
            .epochs
            .get(&epoch)
            .is_none_or(|record| record.original != Some(original));
        if fresh_epoch && room.epochs.len() >= 4096 {
            room.epochs.clear();
        }
        if fresh_epoch {
            room.epochs.insert(
                epoch,
                Epoch {
                    channel: Some(channel),
                    original: Some(original),
                    dirty: room.revoked.clone(),
                    ..Default::default()
                },
            );
        }
        drop(rooms);
        if fresh_epoch || members_changed || seal_changed {
            self.wake(state.room_id()).notify_one();
        }
    }
    /// Prepare without advancing any continuation or claiming ownership.
    pub(super) fn prepare(
        &self,
        app: &HubApp,
        room_id: RoomId,
    ) -> Result<Option<Job>, ScopedRoomError> {
        let state = governance::state(app, room_id)?;
        // A directory hint can start the sweep before the first Space
        // record arrives. Empty evaluators are released after every read,
        // so a job could never satisfy run's same-snapshot check and would
        // retry immediately forever. Admission wakes the sweep on genesis.
        if state.genesis_operation_id().is_none() {
            return Ok(None);
        }
        let journal = &app.scoped_room_runtime.authority_changes().journal;
        let revision = journal.revision();
        let seal = app.scoped_room_runtime.seal_generation(room_id);
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.entry(room_id).or_insert_with(|| Room {
            basis: Arc::clone(&state),
            cursor: None,
            complete: false,
            revision,
            pass_revision: revision,
            sources: BTreeMap::new(),
            revoked: BTreeSet::new(),
            unavailable: BTreeSet::new(),
            epochs: BTreeMap::new(),
            ticket: 0,
            accepted: None,
            seal_generation: seal,
            pruning: false,
            prune_cursor: None,
            changed: BTreeMap::new(),
        });
        if room.accepted.is_some() {
            return Ok(None);
        }
        Self::sync_basis(room, Arc::clone(&state), revision, seal);
        let work = if room.revision != revision {
            if let Some((_, events)) = journal.page(room.revision) {
                let through = events.last().map_or(revision, |(revision, _)| *revision);
                let unique: BTreeSet<_> = events.into_iter().map(|(_, account)| account).collect();
                let accounts = unique
                    .into_iter()
                    .filter_map(|account| {
                        state
                            .membership(account)
                            .map(|incarnation| (account, incarnation))
                    })
                    .collect();
                Work::Changes { accounts, through }
            } else {
                // Lost event names require a bounded new source pass, never a
                // negative made from incomplete journal history.
                room.cursor = None;
                room.complete = false;
                room.pass_revision = revision;
                room.sources.clear();
                room.revoked.clear();
                room.unavailable.clear();
                room.changed.clear();
                for epoch in room.epochs.values_mut() {
                    epoch.dirty.clear();
                    epoch.pending.clear();
                    epoch.reached.clear();
                    epoch.checked.clear();
                }
                let rows: Vec<_> = state.members_after(room.cursor).take(PAGE + 1).collect();
                Work::Discover {
                    next: rows
                        .iter()
                        .take(PAGE)
                        .next_back()
                        .map(|(account, _)| *account),
                    last: rows.len() <= PAGE,
                    accounts: rows.into_iter().take(PAGE).collect(),
                    resync: true,
                }
            }
        } else if room.pruning {
            use std::ops::Bound;
            let rows: Vec<_> = room
                .sources
                .range((
                    room.prune_cursor.map_or(Bound::Unbounded, Bound::Excluded),
                    Bound::Unbounded,
                ))
                .take(PAGE + 1)
                .map(|(account, _)| *account)
                .collect();
            Work::Prune {
                last: rows.len() <= PAGE,
                accounts: rows.into_iter().take(PAGE).collect(),
            }
        } else if !room.complete {
            let rows: Vec<_> = state.members_after(room.cursor).take(PAGE + 1).collect();
            Work::Discover {
                next: rows
                    .iter()
                    .take(PAGE)
                    .next_back()
                    .map(|(account, _)| *account),
                last: rows.len() <= PAGE,
                accounts: rows.into_iter().take(PAGE).collect(),
                resync: false,
            }
        } else if !room.changed.is_empty() {
            Work::Changes {
                accounts: room
                    .changed
                    .iter()
                    .take(PAGE)
                    .map(|(account, incarnation)| (*account, *incarnation))
                    .collect(),
                through: room.revision,
            }
        } else if let Some((epoch, record)) = room
            .epochs
            .iter()
            .find(|(_, record)| !record.dirty.is_empty())
        {
            Work::Epoch {
                epoch: *epoch,
                channel: record.channel.expect("selected epoch channel"),
                accounts: record.dirty.iter().take(PAGE).copied().collect(),
            }
        } else {
            return Ok(None);
        };
        room.ticket = room
            .ticket
            .checked_add(1)
            .expect("source job ticket exhausted");
        Ok(Some(Job {
            room: room_id,
            basis: state,
            revision,
            ticket: room.ticket,
            work,
        }))
    }
    /// Called only after the owner's real one-slot queue accepted the job.
    fn accepted(&self, job: &Job) -> bool {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get_mut(&job.room) else {
            return false;
        };
        if room.accepted.is_some()
            || room.ticket != job.ticket
            || !Arc::ptr_eq(&room.basis, &job.basis)
        {
            return false;
        }
        room.accepted = Some(job.ticket);
        if let Work::Discover { next, resync, .. } = &job.work {
            room.cursor = *next;
            if *resync {
                room.revision = job.revision;
            }
        }
        true
    }
    pub(super) fn run(
        &self,
        app: &Arc<HubApp>,
        job: Job,
    ) -> Result<Vec<AccountId>, ScopedRoomError> {
        let accounts = match &job.work {
            Work::Discover { accounts, .. } | Work::Changes { accounts, .. } => Some(accounts),
            _ => None,
        };
        let mut captured = Vec::new();
        let mut proofs = Vec::new();
        if let Some(accounts) = accounts {
            for (account, incarnation) in accounts {
                let revision = app
                    .scoped_room_runtime
                    .authority_changes()
                    .journal
                    .account_revision(*account);
                let cached = {
                    let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
                    rooms
                        .get(&job.room)
                        .and_then(|room| room.sources.get(account))
                        .filter(|source| {
                            source.incarnation == *incarnation && source.revision == revision
                        })
                        .and_then(|source| source.authority.clone())
                };
                let authority = if cached.is_some() {
                    cached
                } else {
                    match app.scoped_rooms().resolve_authority(job.room, *account) {
                        Ok(authority) => Some(authority),
                        Err(
                            ScopedRoomError::AuthorityUnavailable { .. }
                            | ScopedRoomError::AccountAuthorityUnavailable,
                        ) => None,
                        Err(error) => {
                            self.cancel(&job);
                            return Err(error);
                        }
                    }
                };
                captured.push((*account, *incarnation, revision, authority));
            }
        } else if let Work::Epoch {
            channel, accounts, ..
        } = &job.work
        {
            let authorities = {
                let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
                let room = rooms.get(&job.room).expect("accepted source job");
                accounts
                    .iter()
                    .map(|account| {
                        (
                            *account,
                            room.sources
                                .get(account)
                                .and_then(|source| source.authority.clone()),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            for (account, authority) in authorities {
                let proof = if let Some(authority) = authority {
                    match key_bundle::current_account_revocation_exposure(
                        app, &job.basis, *channel, &authority,
                    ) {
                        Ok(proof) => Ok(proof),
                        Err(ScopedRoomError::Pending { .. }) => Err(()),
                        Err(error) => {
                            self.cancel(&job);
                            return Err(error);
                        }
                    }
                } else {
                    Err(())
                };
                proofs.push((account, proof));
            }
        }
        // Complete only against the actual current full-pass/source fence.
        let current = match governance::state(app, job.room) {
            Ok(state) => state,
            Err(error) => {
                self.cancel(&job);
                return Err(error);
            }
        };
        let revision = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms.get_mut(&job.room).expect("accepted source job");
        if room.accepted != Some(job.ticket) {
            return Ok(Vec::new());
        }
        room.accepted = None;
        if !Arc::ptr_eq(&current, &job.basis) || revision != job.revision {
            if matches!(job.work, Work::Discover { .. } | Work::Prune { .. }) {
                room.cursor = None;
                room.complete = false;
                room.pass_revision = revision;
                room.pruning = false;
                room.prune_cursor = None;
            }
            return Ok(Vec::new());
        }
        let mut affected = Vec::new();
        for (account, incarnation, source_revision, authority) in captured {
            let revoked = authority.as_ref().is_some_and(|authority| {
                authority
                    .governance()
                    .reduction()
                    .devices
                    .iter()
                    .any(|device| {
                        device
                            .generations
                            .iter()
                            .any(|generation| !generation.freezes.is_empty())
                    })
            });
            let changed = room.sources.get(&account).is_none_or(|old| {
                old.incarnation != incarnation
                    || old
                        .authority
                        .as_ref()
                        .map(|authority| authority.commitment())
                        != authority.as_ref().map(|authority| authority.commitment())
            });
            room.unavailable.remove(&account);
            room.revoked.remove(&account);
            if authority.is_none() {
                room.unavailable.insert(account);
            }
            if revoked {
                room.revoked.insert(account);
            }
            let commitment = authority
                .as_ref()
                .map(|authority| authority.commitment().clone());
            if room.changed.get(&account) == Some(&incarnation) {
                room.changed.remove(&account);
            }
            room.sources.insert(
                account,
                Source {
                    incarnation,
                    authority,
                    revision: source_revision,
                },
            );
            if changed {
                if revoked {
                    affected.push(account);
                }
                // Only this changed account's outcomes are invalidated.
                for epoch in room.epochs.values_mut() {
                    let already_checked = commitment
                        .as_ref()
                        .is_some_and(|commitment| epoch.checked.get(&account) == Some(commitment));
                    if !already_checked {
                        epoch.pending.remove(&account);
                        epoch.reached.remove(&account);
                        epoch.dirty.remove(&account);
                        epoch.checked.remove(&account);
                        if revoked {
                            epoch.dirty.insert(account);
                        }
                    }
                }
            }
        }
        match job.work {
            Work::Discover { last, .. } => {
                if last && room.pass_revision == revision {
                    room.pruning = true;
                    room.prune_cursor = None;
                } else if last {
                    room.cursor = None;
                    room.pass_revision = revision;
                }
            }
            Work::Changes { through, .. } => {
                room.revision = through;
            }
            Work::Epoch { epoch, .. } => {
                if let Some(record) = room.epochs.get_mut(&epoch) {
                    for (account, proof) in proofs {
                        record.dirty.remove(&account);
                        record.pending.remove(&account);
                        record.reached.remove(&account);
                        if proof.is_ok()
                            && let Some(authority) = room
                                .sources
                                .get(&account)
                                .and_then(|source| source.authority.as_ref())
                        {
                            record
                                .checked
                                .insert(account, authority.commitment().clone());
                        }
                        match proof {
                            Ok(Some(proof)) => {
                                affected.push(account);
                                record.reached.insert(account, proof);
                            }
                            Err(()) => {
                                record.pending.insert(account);
                            }
                            Ok(None) => {}
                        }
                    }
                }
            }
            Work::Prune { accounts, last } => {
                room.prune_cursor = accounts.last().copied();
                for account in accounts {
                    if room.sources.get(&account).is_some_and(|source| {
                        current.membership(account) != Some(source.incarnation)
                    }) {
                        room.sources.remove(&account);
                        room.revoked.remove(&account);
                        room.unavailable.remove(&account);
                        for epoch in room.epochs.values_mut() {
                            epoch.dirty.remove(&account);
                            epoch.pending.remove(&account);
                            epoch.reached.remove(&account);
                            epoch.checked.remove(&account);
                        }
                    }
                }
                if last && room.pass_revision == revision {
                    room.complete = true;
                    room.pruning = false;
                } else if last {
                    room.cursor = None;
                    room.pruning = false;
                    room.pass_revision = revision;
                }
            }
        }
        Ok(affected)
    }
    pub(super) fn permission_room_ready(&self, app: &HubApp, room_id: RoomId) {
        let candidates = {
            let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
            rooms
                .get(&room_id)
                .map(|room| {
                    room.epochs
                        .values()
                        .filter(|epoch| !epoch.pending.is_empty())
                        .filter_map(|epoch| epoch.channel)
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default()
        };
        let ready = candidates
            .into_iter()
            .filter(|channel| {
                super::index::require_scope_permission_fresh(app.store(), room_id, *channel).is_ok()
            })
            .collect();
        self.permission_ready(room_id, &ready);
    }
    pub(super) fn permission_ready(&self, room_id: RoomId, channels: &BTreeSet<RoomChannelId>) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = false;
        if let Some(room) = rooms.get_mut(&room_id) {
            let basis = Arc::clone(&room.basis);
            for epoch in room.epochs.values_mut() {
                if epoch.channel.is_some_and(|line| {
                    channels.contains(&line)
                        || channels
                            .iter()
                            .any(|channel| basis.channel_line(*channel) == Some(line))
                }) {
                    changed |= !epoch.pending.is_empty();
                    epoch.dirty.append(&mut epoch.pending);
                }
            }
        }
        drop(rooms);
        if changed {
            self.wake(room_id).notify_one();
        }
    }

    /// A job the sweep's blocking task lost (it panicked): its claim is
    /// released so the next job can run.
    pub(super) fn abandon(&self, job: &Job) {
        self.cancel(job);
    }
    /// A bundle line's exposure waits on the send or `KeyWanted` path: when
    /// what it waits for is a few changed members' sources, or a few accounts'
    /// epoch checks, capture them right here -- one bounded metadata read per
    /// account -- instead of waiting for the sweep's next source pass, and
    /// wake the sweep for anything larger. Returns whether anything ran.
    pub(super) fn capture_now(&self, app: &Arc<HubApp>, room: RoomId) -> bool {
        let mut ran = false;
        for _ in 0..2 {
            let Ok(Some(job)) = self.prepare(app, room) else {
                break;
            };
            let small = match &job.work {
                Work::Changes { accounts, .. } => accounts.len() <= INLINE_CAPTURE,
                Work::Epoch { accounts, .. } => accounts.len() <= INLINE_CAPTURE,
                Work::Discover { .. } | Work::Prune { .. } => false,
            };
            if !small || !self.accepted(&job) {
                break;
            }
            if self.run(app, job).is_err() {
                break;
            }
            ran = true;
        }
        if !ran {
            self.wake(room).notify_one();
        }
        ran
    }
    fn cancel(&self, job: &Job) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(room) = rooms.get_mut(&job.room) {
            if room.accepted == Some(job.ticket) {
                room.accepted = None;
            }
            if matches!(job.work, Work::Discover { .. } | Work::Prune { .. }) {
                room.cursor = None;
                room.complete = false;
                room.pruning = false;
            }
        }
    }
    pub(super) fn exposure(
        &self,
        app: &HubApp,
        state: &GovernanceState,
        epoch: ChannelKeyEpochId,
        original: RoomOperationId,
    ) -> Result<Option<AccountRevocationExposure>, ScopedRoomError> {
        let revision = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(room) = rooms.get(&state.room_id()) else {
            return Err(ScopedRoomError::Pending { missing: 1 });
        };
        let Some(record) = room.epochs.get(&epoch) else {
            return Err(ScopedRoomError::Pending { missing: 1 });
        };
        if record.original != Some(original) {
            return Err(ScopedRoomError::Pending { missing: 1 });
        }
        // A reached source is revalidated pointwise by the caller before
        // rotation. It need not wait for unrelated negative source capture.
        if let Some((_, proof)) = record.reached.first_key_value() {
            return Ok(Some(proof.clone()));
        }
        if !room.complete
            || room.revision != revision
            || !room.basis.same_membership_sources(state)
            || !room.unavailable.is_empty()
            || !room.changed.is_empty()
            || !record.dirty.is_empty()
            || !record.pending.is_empty()
            || record.original != Some(original)
        {
            return Err(ScopedRoomError::Pending { missing: 1 });
        }
        Ok(None)
    }
    /// The receive event supplies one authenticated chunk transiently. Store
    /// only typed metadata results; another reader's grant is never retained.
    pub(super) fn note_own_chunk(
        &self,
        app: &Arc<HubApp>,
        state: Arc<GovernanceState>,
        epoch: &hub_room::ScopedChannelKeyEpoch,
        header: &hub_core::key_bundle::KeyBundleHeader,
        chunk: &hub_core::key_bundle::KeyBundleChunk,
        bytes: &[u8],
    ) -> Result<(), ScopedRoomError> {
        self.note_epoch(
            app,
            Arc::clone(&state),
            header.line_id,
            epoch.epoch_id,
            epoch.operation_id,
        );
        let revision = app
            .scoped_room_runtime
            .authority_changes()
            .journal
            .revision();
        let accounts: BTreeSet<_> = chunk
            .groups
            .as_slice()
            .iter()
            .map(|group| group.target_account_id)
            .collect();
        let mut checked = Vec::new();
        for account in accounts {
            let authority = match app
                .scoped_rooms()
                .resolve_authority(state.room_id(), account)
            {
                Ok(authority) => authority,
                Err(
                    ScopedRoomError::AuthorityUnavailable { .. }
                    | ScopedRoomError::AccountAuthorityUnavailable,
                ) => continue,
                Err(error) => return Err(error),
            };
            match key_bundle::account_revocation_exposure_with_chunk(
                app,
                &state,
                header.line_id,
                &authority,
                Some((header, chunk, bytes)),
            ) {
                Ok(proof) => checked.push((account, authority.commitment().clone(), proof)),
                Err(ScopedRoomError::Pending { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        let current = governance::state(app, state.room_id())?;
        if !Arc::ptr_eq(&state, &current)
            || revision
                != app
                    .scoped_room_runtime
                    .authority_changes()
                    .journal
                    .revision()
        {
            return Err(ScopedRoomError::Pending { missing: 1 });
        }
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(record) = rooms
            .get_mut(&state.room_id())
            .and_then(|room| room.epochs.get_mut(&epoch.epoch_id))
        {
            for (account, commitment, proof) in checked {
                record.dirty.remove(&account);
                record.pending.remove(&account);
                record.reached.remove(&account);
                record.checked.insert(account, commitment);
                if let Some(proof) = proof {
                    record.reached.insert(account, proof);
                }
            }
        }
        drop(rooms);
        self.wake(state.room_id()).notify_one();
        Ok(())
    }
}

/// A real owner queue. Refusal leaves the source cursor/ticket unaccepted.
#[derive(Default)]
pub(super) struct JobQueue(Option<Job>);
impl JobQueue {
    pub(super) fn enqueue(&mut self, sources: &Sources, job: Job) -> bool {
        if self.0.is_some() {
            return false;
        }
        self.0 = Some(job);
        if !sources.accepted(self.0.as_ref().expect("owned job")) {
            self.0 = None;
            return false;
        }
        true
    }
    pub(super) fn take(&mut self) -> Option<Job> {
        self.0.take()
    }
}

#[cfg(any(test, feature = "scale-lab"))]
pub(super) fn drain_for_test(app: &Arc<HubApp>, room: RoomId) -> Result<(), ScopedRoomError> {
    let mut queue = JobQueue::default();
    loop {
        let Some(job) = app
            .scoped_room_runtime
            .bundle_sources()
            .prepare(app, room)?
        else {
            break;
        };
        assert!(queue.enqueue(app.scoped_room_runtime.bundle_sources(), job));
        let job = queue.take().expect("accepted job");
        app.scoped_room_runtime.bundle_sources().run(app, job)?;
    }
    Ok(())
}
