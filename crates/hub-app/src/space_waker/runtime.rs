//! One waker's pass (#170): become the Space's active waker when presence
//! says so, take the newly admitted messages whose shared delay elapsed,
//! resolve their typed targets against the stored member registrations, and
//! send one coalesced `SPACE_WAKE` per member mailbox. A lost wake only
//! delays a notice.

use super::{
    mailbox::{DeliveryResult, FrameReply, FrameSource, SpaceWakeDelivery, WakeEntry},
    registrations::{
        DeliveryIndex, Interest, RoomRegistrationIndex, RouteEntries, RouteKey, RoutedEntry,
        WakeDevice, route_key,
    },
};
use crate::{
    push_registration::PushNetwork, scoped_room::SpaceWakeTargetClass,
    sibling_wake::SIBLING_WAKE_DELAY,
};
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    mailbox::requests::MAX_SPACE_WAKE_TARGETS,
    space_wake::{SpaceWakeMailboxRoute, SpaceWakeStore},
};
use hub_store::SpaceWakeWakerRegistration;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque, hash_map::Entry},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};
use tokio::{
    sync::watch,
    task::JoinSet,
    time::{Instant, timeout_at},
};

/// The quiet period after an accepted mention frame for a phone.
const MENTION_COALESCE: Duration = Duration::from_secs(30);
/// The quiet period after an accepted ALL-level frame for a phone.
const ALL_COALESCE: Duration = Duration::from_secs(5 * 60);
/// A message older than this never wakes anyone; the phone syncs it anyway.
const MAX_MESSAGE_AGE_MS: u64 = 10 * 60 * 1_000;
/// [`MAX_MESSAGE_AGE_MS`] since this device took the message, which a waiting message never
/// outlives whatever time its author signed.
const MAX_MESSAGE_AGE: Duration = Duration::from_millis(MAX_MESSAGE_AGE_MS);
/// How often a pass runs without a notification; short enough to take over
/// from a lapsed waker, long enough to stay quiet.
const PASS_INTERVAL: Duration = Duration::from_secs(5);
/// How many member mailboxes one mention wakes at once.
const DELIVERY_CONCURRENCY: usize = 4;
/// The one deadline one mention's deliveries share.
#[cfg(not(test))]
const MENTION_DEADLINE: Duration = Duration::from_secs(10);
#[cfg(test)]
const MENTION_DEADLINE: Duration = Duration::from_millis(300);
/// How long a failed route stays quiet before the next attempt.
const ROUTE_BACKOFF_MIN: Duration = Duration::from_secs(30);
/// The longest a failed route stays quiet.
const ROUTE_BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);
/// How many member-supplied route keys may keep a quiet period at once.
const MAX_ROUTE_BACKOFF: usize = 4_096;

type Message = (RoomId, RoomChannelId, RoomOperationId);
type Cooldowns = Arc<Mutex<DeviceCooldowns>>;

#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct CooldownKey {
    room: RoomId,
    device: WakeDevice,
    mention: bool,
}

impl CooldownKey {
    fn new(room: RoomId, target: WakeTarget) -> Self {
        Self {
            room,
            device: target.device,
            mention: target.class == SpaceWakeTargetClass::Mention,
        }
    }
}

#[derive(Default)]
struct DeviceCooldowns {
    by_target: HashMap<CooldownKey, Instant>,
    by_deadline: BTreeSet<(Instant, CooldownKey)>,
    changes: Vec<(CooldownKey, bool)>,
}

impl DeviceCooldowns {
    fn prune(&mut self, now: Instant) {
        while self
            .by_deadline
            .first()
            .is_some_and(|(until, _)| *until <= now)
        {
            if let Some((_, key)) = self.by_deadline.pop_first() {
                self.by_target.remove(&key);
                self.changes.push((key, true));
            }
        }
    }

    fn blocks(&self, room: RoomId, target: WakeTarget, now: Instant) -> bool {
        self.by_target
            .get(&CooldownKey::new(room, target))
            .is_some_and(|until| *until > now)
    }

    fn accept(&mut self, room: RoomId, target: WakeTarget, now: Instant) {
        let key = CooldownKey::new(room, target);
        let quiet = match target.class {
            SpaceWakeTargetClass::Mention => MENTION_COALESCE,
            SpaceWakeTargetClass::All => ALL_COALESCE,
        };
        let until = now + quiet;
        if let Some(previous) = self.by_target.insert(key, until) {
            self.by_deadline.remove(&(previous, key));
        }
        self.by_deadline.insert((until, key));
        self.changes.push((key, false));
    }
}

/// Changes use the same keys that parked a post. A materialized route
/// watches its phones even when its cursor is stopped on an earlier page.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Watch {
    Device(WakeDevice),
    Parked(RouteKey, Interest),
}

#[derive(Default)]
struct RegistrationsWaiting {
    by_room: HashMap<RoomId, HashMap<Watch, HashSet<Message>>>,
}

impl RegistrationsWaiting {
    fn subscribe(&mut self, message: Message, round: &mut WakeRound) {
        let watchers = self.by_room.entry(message.0).or_default();
        for key in round.new_watches.drain(..) {
            if round.watches.insert(key.clone()) {
                watchers.entry(key).or_default().insert(message);
            }
        }
    }

    fn finish(&mut self, message: Message, round: WakeRound) {
        let Entry::Occupied(mut room) = self.by_room.entry(message.0) else {
            return;
        };
        for watch in round.watches {
            if let Entry::Occupied(mut entry) = room.get_mut().entry(watch) {
                entry.get_mut().remove(&message);
                if entry.get().is_empty() {
                    entry.remove();
                }
            }
        }
        if room.get().is_empty() {
            room.remove();
        }
    }

    fn affected(
        &self,
        room: RoomId,
        index: &DeliveryIndex,
        device: WakeDevice,
    ) -> HashSet<Message> {
        let mut affected = HashSet::new();
        if let Some(watchers) = self.by_room.get(&room) {
            let mut collect = |watch| {
                if let Some(messages) = watchers.get(&watch) {
                    affected.extend(messages);
                }
            };
            collect(Watch::Device(device));
            if let Some(old) = index.row(device) {
                for store in old.registration.stores.as_slice() {
                    for &interest in index.interests(device) {
                        collect(Watch::Parked(route_key(&store.mailbox), interest));
                    }
                }
            }
        }
        affected
    }
}

struct PendingWake {
    taken: Instant,
    created_at_ms: u64,
    round: Option<WakeRound>,
}

/// One waker's in-memory pass state.
pub(crate) struct SpaceWaker {
    app: std::sync::Arc<crate::HubApp>,
    device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
    delivery: SpaceWakeDelivery,
    /// Messages waiting for their shared sibling-wake delay.
    pending: BTreeMap<(Instant, Message), PendingWake>,
    queued: HashMap<Message, Instant>,
    waiting: RegistrationsWaiting,
    /// A separate quiet period for each phone and wake class.
    coalesce: Cooldowns,
    /// Loaded once per room and updated in place on registration changes.
    rooms: BTreeMap<RoomId, DeliveryIndex>,
    retry_rooms: BTreeSet<RoomId>,
    /// Routes that failed or asked for quiet, with when they may try again.
    backoff: RouteBackoffs,
    fanouts: FanoutCache,
    #[cfg(test)]
    registration_read_fault: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    registration_reads: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    peak_expansion: (usize, usize),
    #[cfg(test)]
    test_presence: Option<AccountId>,
}

impl SpaceWaker {
    pub(crate) fn new(
        app: std::sync::Arc<crate::HubApp>,
        device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
        delivery: SpaceWakeDelivery,
    ) -> Self {
        Self {
            app,
            device,
            delivery,
            pending: BTreeMap::new(),
            queued: HashMap::new(),
            waiting: RegistrationsWaiting::default(),
            coalesce: Cooldowns::default(),
            rooms: BTreeMap::new(),
            retry_rooms: BTreeSet::new(),
            backoff: RouteBackoffs::default(),
            fanouts: FanoutCache::default(),
            #[cfg(test)]
            registration_read_fault: Arc::default(),
            #[cfg(test)]
            registration_reads: Arc::default(),
            #[cfg(test)]
            peak_expansion: (0, 0),
            #[cfg(test)]
            test_presence: None,
        }
    }

    fn refresh_cooldowns(&mut self) {
        let changes = {
            let mut held = self.coalesce.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut held.changes)
        };
        for (key, enabled) in changes {
            if let Some(index) = self.rooms.get_mut(&key.room) {
                index.selectable(key.device, key.mention, enabled);
            }
        }
    }

    // An overflow or a governance update can replace individual deltas
    // with one invalidation. Compare the refreshed rows before discarding
    // the old route memberships used by sleeping rounds.
    fn refresh_rooms(
        &mut self,
        rooms: BTreeSet<RoomId>,
        now: Instant,
        now_ms: u64,
        mut current: Option<(Message, &mut WakeRound)>,
    ) {
        for room in rooms {
            if !self.waiting.by_room.contains_key(&room) {
                self.rooms.remove(&room);
                continue;
            }
            let Some(fresh) = load_room(&self.app, room, now_ms, &self.coalesce) else {
                self.retry_rooms.insert(room);
                continue;
            };
            for row in fresh.rows() {
                self.wake_moved(row, now, current.as_mut());
            }
            self.rooms.insert(room, fresh);
        }
    }

    fn wake_moved(
        &mut self,
        row: &SpaceWakeWakerRegistration,
        now: Instant,
        current: Option<&mut (Message, &mut WakeRound)>,
    ) {
        let room = row.room;
        let device = (row.account, row.device);
        let Some(index) = self.rooms.get(&room) else {
            return;
        };
        if index
            .row(device)
            .is_some_and(|old| old.registration.stores == row.registration.stores)
        {
            return;
        }
        // The pass has popped the current message, but its subscriptions
        // still refer to the old index. Resolve those before replacing it.
        let mut affected = self.waiting.affected(room, index, device);
        if let Some((message, round)) = current
            && affected.remove(message)
        {
            round.changed.insert(device);
        }
        for message in affected {
            let Some(due) = self.queued.get_mut(&message) else {
                continue;
            };
            let Some(mut pending) = self.pending.remove(&(*due, message)) else {
                continue;
            };
            if let Some(round) = &mut pending.round {
                round.changed.insert(device);
                *due = now;
            }
            self.pending.insert((*due, message), pending);
        }
    }

    fn registration_changed(&mut self, row: SpaceWakeWakerRegistration, now: Instant) {
        self.wake_moved(&row, now, None);
        if let Some(index) = self.rooms.get_mut(&row.room) {
            index_registration(index, &self.app, &self.coalesce, row);
        }
    }

    /// One bounded pass at `now_ms`.
    pub(crate) async fn pass(&mut self, now_ms: u64) {
        let app = Arc::clone(&self.app);
        let device = Arc::clone(&self.device);
        let now = Instant::now();
        self.coalesce
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .prune(now);
        self.refresh_cooldowns();
        self.fanouts.prune();
        let local = app
            .scoped_rooms()
            .space_wake_local()
            .map(|(_, account)| account);
        #[cfg(test)]
        let local = local.or(self.test_presence);
        let Some(local_account) = local else {
            app.sibling_wake.set_space_wake_wanted(false);
            return;
        };
        let mut rebuild = std::mem::take(&mut self.retry_rooms);
        rebuild.extend(app.sibling_wake.take_space_wake_registration_rooms());
        self.refresh_rooms(rebuild, now, now_ms, None);
        for change in app.sibling_wake.take_space_wake_registration_changes() {
            let room_id = change.room();
            match change {
                crate::sibling_wake::SpaceWakeRegistrationChange::Set(row) => {
                    self.registration_changed(*row, now);
                }
                crate::sibling_wake::SpaceWakeRegistrationChange::Clear {
                    account, device, ..
                } => {
                    if let Some(index) = self.rooms.get_mut(&room_id) {
                        index.clear((account, device));
                    }
                }
            }
        }
        let store = app.store();
        let mirrored = app.scoped_rooms().mirrored_spaces();
        let opt_in = app.scoped_rooms().waker_spaces();
        let mut candidates: BTreeSet<RoomId> =
            mirrored.iter().chain(opt_in.iter()).copied().collect();
        candidates.extend(store.space_wake_registration_rooms().unwrap_or_default());

        let mut active_rooms = BTreeSet::new();
        for room_id in &candidates {
            let consented = mirrored.contains(room_id) || opt_in.contains(room_id);
            if !consented {
                // The switch went off: the member devices see the hint go and
                // clear their own rows; this waker keeps no stale copy.
                let _ = store.clear_space_wake_registrations(*room_id);
                self.rooms.remove(room_id);
                continue;
            }
            let wanted = app.scoped_rooms().is_waker(*room_id);
            app.scoped_rooms().set_space_waker_hint(*room_id, wanted);
            if !wanted {
                // Losing the standing stops the wakes; the rows stay in case
                // the standing returns, and readers already ignore the hint.
                continue;
            }
            match app
                .scoped_rooms()
                .space_wake_membership(*room_id, local_account)
            {
                Some(true) => {}
                Some(false) => {
                    let _ = store.clear_space_wake_registrations(*room_id);
                    self.rooms.remove(room_id);
                    continue;
                }
                None => continue,
            }
            let active =
                app.scoped_rooms()
                    .space_wake_active_waker(*room_id, device.device_id(), now_ms);
            #[cfg(test)]
            let active = active || self.test_presence == Some(local_account);
            if !active {
                // Another waker is first: store registrations, stay ready.
                continue;
            }
            active_rooms.insert(*room_id);
        }
        app.sibling_wake
            .set_space_wake_wanted(!active_rooms.is_empty());

        for (message, (taken, created_at_ms)) in app.sibling_wake.take_space_admitted() {
            if let Entry::Vacant(entry) = self.queued.entry(message) {
                entry.insert(taken + SIBLING_WAKE_DELAY);
                self.pending.insert(
                    (taken + SIBLING_WAKE_DELAY, message),
                    PendingWake {
                        taken,
                        created_at_ms,
                        round: None,
                    },
                );
            }
        }

        // Only entries due at the start of this pass get a turn. A round
        // that used its deadline resumes on the existing pass trigger.
        while self
            .pending
            .first_key_value()
            .is_some_and(|((due, _), _)| *due <= now)
        {
            let Some(((_, message), mut pending)) = self.pending.pop_first() else {
                break;
            };
            let current = Instant::now();
            let current_ms = now_ms.saturating_add(elapsed_ms(now, current));
            let value = (pending.taken, pending.created_at_ms);
            let next_due = if !may_wait(value, current, current_ms) {
                None
            } else {
                let expires = expiry(value, current, current_ms);
                if active_rooms.contains(&message.0) {
                    self.wake_due(message, current_ms, current, expires, &mut pending.round)
                        .await
                } else {
                    Some(current + PASS_INTERVAL)
                }
                .map(|due| due.min(expires).max(now + Duration::from_millis(1)))
            };
            if let Some(due) = next_due {
                if let Some(round) = &mut pending.round {
                    self.waiting.subscribe(message, round);
                }
                self.queued.insert(message, due);
                self.pending.insert((due, message), pending);
            } else {
                if let Some(round) = pending.round {
                    self.waiting.finish(message, round);
                }
                self.queued.remove(&message);
            }
        }
    }

    #[cfg(test)]
    pub(crate) async fn wake_message(
        &mut self,
        message: Message,
        created_at_ms: u64,
        now_ms: u64,
        now: Instant,
    ) -> bool {
        if !may_wait((now, created_at_ms), now, now_ms) {
            return false;
        }
        self.wake_due(
            message,
            now_ms,
            now,
            expiry((now, created_at_ms), now, now_ms),
            &mut None,
        )
        .await
        .is_some()
    }

    async fn wake_due(
        &mut self,
        message @ (room_id, channel_id, operation): Message,
        now_ms: u64,
        now: Instant,
        expires: Instant,
        pending: &mut Option<WakeRound>,
    ) -> Option<Instant> {
        let app = Arc::clone(&self.app);
        let scoped = app.scoped_rooms();
        let facts =
            match scoped.space_wake_message_facts(&self.device, room_id, channel_id, operation) {
                Ok(Some(facts)) => facts,
                Ok(None) => return None,
                Err(_) => return Some(now + PASS_INTERVAL),
            };
        if facts.deleted || facts.held_for_review || facts.newcomer {
            return None;
        }
        if facts.poll_pending {
            return Some(now + PASS_INTERVAL);
        }

        let first = pending.is_none();
        let round = pending.get_or_insert_with(WakeRound::default);
        if first
            || !round.changed.is_empty()
            || round
                .parked
                .first_key_value()
                .is_some_and(|((due, _), _)| *due <= now)
        {
            // Membership and roles may have changed during an earlier dial.
            let rebuild = app.sibling_wake.take_space_wake_registration_rooms();
            self.refresh_rooms(rebuild, now, now_ms, Some((message, round)));
            let index = match self.rooms.entry(room_id) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let Some(index) = load_room(&app, room_id, now_ms, &self.coalesce) else {
                        if first {
                            *pending = None;
                        }
                        return Some(now + PASS_INTERVAL);
                    };
                    entry.insert(index)
                }
            };
            let interests = facts
                .member_refs
                .iter()
                .copied()
                .chain(facts.reply_author)
                .map(Interest::Member)
                .chain(facts.role_refs.iter().copied().map(Interest::Role))
                .chain([Interest::All, Interest::Channel(channel_id)]);
            let Selection { rows, routes } = round.select(
                index,
                &self.backoff,
                now,
                first.then_some(interests).into_iter().flatten(),
            );
            if !rows.is_empty() {
                let index =
                    scoped.space_wake_registration_index(room_id, rows.into_values().collect());
                let targets =
                    scoped.space_wake_targets(room_id, channel_id, &facts, &index, now_ms);
                let coalesce = self.coalesce.lock().unwrap_or_else(PoisonError::into_inner);
                let mut added = group_routes(
                    &index,
                    targets
                        .into_iter()
                        .map(|target| (target.account, target.class, target.devices)),
                    |target| !coalesce.blocks(room_id, target, now),
                    |key| !routes.contains(key),
                );
                for route in &mut added.ready {
                    round.new_watches.extend(
                        route
                            .entries
                            .iter()
                            .flat_map(|entry| entry.devices.iter().copied().map(Watch::Device)),
                    );
                    self.fanouts.share(route);
                }
                round.ready.append(&mut added.ready);
                #[cfg(test)]
                {
                    self.peak_expansion.0 = self.peak_expansion.0.max(round.ready.len());
                    let entries = round.ready.iter().map(|route| route.entries.len()).sum();
                    self.peak_expansion.1 = self.peak_expansion.1.max(entries);
                }
            }
        }
        let device = Arc::clone(&self.device);
        #[cfg(test)]
        let registration_read_fault = Arc::clone(&self.registration_read_fault);
        #[cfg(test)]
        let registration_reads = Arc::clone(&self.registration_reads);
        let validate = move |route: &SpaceWakeMailboxRoute, entries: &mut FrameTargets| {
            let scoped = app.scoped_rooms();
            let mut facts =
                match scoped.space_wake_message_facts(&device, room_id, channel_id, operation) {
                    Ok(Some(facts)) => facts,
                    Ok(None) => {
                        entries.clear();
                        return FrameCheck::default();
                    }
                    Err(_) => {
                        return FrameCheck {
                            retry: std::mem::take(entries),
                            ..FrameCheck::default()
                        };
                    }
                };
            if facts.deleted || facts.held_for_review || facts.newcomer {
                entries.clear();
                return FrameCheck::default();
            }
            if facts.poll_pending {
                return FrameCheck {
                    retry: std::mem::take(entries),
                    ..FrameCheck::default()
                };
            }

            // A current read for each device in this frame distinguishes a
            // cleared row from a failure and supplies replacement routes.
            let mut seen = HashSet::new();
            let mut failed = HashSet::new();
            let mut rows = Vec::new();
            let mut stores = HashMap::new();
            for &(_, target) in entries.iter() {
                if !seen.insert(target.device) {
                    continue;
                }
                #[cfg(test)]
                if registration_read_fault.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    failed.insert(target.device);
                    continue;
                }
                let (account, device) = target.device;
                #[cfg(test)]
                registration_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match app
                    .store()
                    .space_wake_registration(room_id, account, device)
                {
                    Ok(Some(registration)) => {
                        stores.insert(
                            target.device,
                            (registration.revision, registration.stores.clone()),
                        );
                        rows.push(SpaceWakeWakerRegistration {
                            room: room_id,
                            account,
                            device,
                            registration,
                        });
                    }
                    Ok(None) => {}
                    Err(_) => {
                        failed.insert(target.device);
                    }
                }
            }
            let accounts: HashSet<_> = rows.iter().map(|row| row.account).collect();
            facts
                .member_refs
                .retain(|account| accounts.contains(account));
            facts.reply_author = facts
                .reply_author
                .filter(|account| accounts.contains(account));
            let index = scoped.space_wake_registration_index(room_id, rows);
            let current_ms = now_ms.saturating_add(elapsed_ms(now, Instant::now()));
            let eligible: HashMap<_, _> = scoped
                .space_wake_targets(room_id, channel_id, &facts, &index, current_ms)
                .into_iter()
                .flat_map(|target| {
                    target
                        .devices
                        .into_iter()
                        .map(move |device| ((target.account, device), target.class))
                })
                .collect();

            let mut check = FrameCheck::default();
            entries.retain_mut(|(entry, target)| {
                if failed.contains(&target.device) {
                    check.retry.push((*entry, *target));
                    return false;
                }
                let Some(&class) = eligible.get(&target.device) else {
                    return false;
                };
                let Some((revision, stores)) = stores.get(&target.device) else {
                    return false;
                };
                target.class = class;
                let stores = stores.as_slice();
                if stores
                    .iter()
                    .any(|store| store.mailbox == *route && (store.grant_id, store.slot) == *entry)
                {
                    return true;
                }
                check
                    .replacements
                    .extend(stores.iter().cloned().map(|store| Replacement {
                        store,
                        target: *target,
                        revision: *revision,
                    }));
                false
            });
            check
        };
        self.deliver_round(room_id, round, expires, validate).await;
        self.refresh_cooldowns();
        round.next_due()
    }

    async fn deliver_round(
        &mut self,
        room: RoomId,
        round: &mut WakeRound,
        expires: Instant,
        validate: impl Fn(&SpaceWakeMailboxRoute, &mut FrameTargets) -> FrameCheck
        + Send
        + Sync
        + 'static,
    ) -> Dispatch {
        let deadline = expires.min(Instant::now() + MENTION_DEADLINE);
        let scope = Arc::new(RoundDispatch {
            room,
            coalesce: Arc::clone(&self.coalesce),
            phones: Arc::clone(&round.phones),
            validate,
        });
        let mut tasks = JoinSet::new();
        let mut active: HashMap<RouteKey, Option<DeliveryRoute>> = HashMap::new();
        let mut report = Dispatch::default();
        let mut yielded = Vec::new();
        loop {
            while tasks.len() < DELIVERY_CONCURRENCY && Instant::now() < deadline {
                let Some(route) = round.next_route(&self.backoff, Instant::now()) else {
                    break;
                };
                match active.entry(route.key.clone()) {
                    Entry::Occupied(mut held) => {
                        if let Some(waiting) = held.get_mut() {
                            waiting.merge(route);
                        } else {
                            held.insert(Some(route));
                        }
                        continue;
                    }
                    Entry::Vacant(entry) => {
                        entry.insert(None);
                    }
                }
                let delivery = self.delivery.clone();
                let scope = Arc::clone(&scope);
                tasks.spawn(async move { send_route(route, delivery, scope, deadline).await });
                report.started += 1;
            }
            let Some(joined) = tasks.join_next().await else {
                break;
            };
            let Ok(attempt) = joined else {
                continue;
            };
            let RouteAttempt {
                mut route,
                result,
                changes,
            } = attempt;
            let now = Instant::now();
            if let Some(waiting) = active.remove(&route.key).flatten() {
                route.merge(waiting);
            }
            if !changes.retry.is_empty() {
                let mut retry = RouteGroup::new(route.mailbox.clone());
                for (entry, target) in changes.retry {
                    retry.add(entry, target.device);
                }
                round.defer(now + PASS_INTERVAL, retry.route);
            }
            let mut replacements = HashMap::new();
            for replacement in changes.replacements {
                let key = route_key(&replacement.store.mailbox);
                let entry = (replacement.store.grant_id, replacement.store.slot);
                if round.rerouted.insert((
                    key.clone(),
                    entry,
                    replacement.target.device,
                    replacement.revision,
                )) {
                    replacements
                        .entry(key)
                        .or_insert_with(|| RouteGroup::new(replacement.store.mailbox))
                        .add(entry, replacement.target.device);
                }
            }
            if let Some(replacement) = replacements.remove(&route.key) {
                route.merge(replacement.route);
            }
            round
                .ready
                .extend(replacements.into_values().map(|group| group.route));

            match result {
                DeliveryResult::Completed | DeliveryResult::Skipped => report.completed += 1,
                DeliveryResult::TimedOut => report.timed_out += 1,
                DeliveryResult::Failed | DeliveryResult::RetryAfter(_) => report.failed += 1,
                DeliveryResult::Yielded => {
                    yielded.push(route);
                    continue;
                }
            }
            if let Some(until) = self.backoff.record(route.key.clone(), result, now) {
                tracing::debug!(?result, "a Space wake route will retry");
                round.defer(until, route);
            } else if route.seek() {
                round.ready.push_back(route);
            }
        }
        report.unstarted = round.ready.len();
        round.ready.extend(yielded);
        round.ready.extend(active.into_values().flatten());
        report
    }
}

fn elapsed_ms(from: Instant, to: Instant) -> u64 {
    to.saturating_duration_since(from)
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn expiry(value: (Instant, u64), now: Instant, now_ms: u64) -> Instant {
    let signed_left = value
        .1
        .saturating_add(MAX_MESSAGE_AGE_MS)
        .saturating_sub(now_ms);
    (value.0 + MAX_MESSAGE_AGE)
        .min(now + Duration::from_millis(signed_left.min(MAX_MESSAGE_AGE_MS)))
        + Duration::from_millis(1)
}

/// Whether a message taken at `value.0` and signed at `value.1` may still wait for its wake at
/// `now`: within [`MAX_MESSAGE_AGE_MS`] of its signed time and, external findings 5, B9,
/// within [`MAX_MESSAGE_AGE`] of when this device took it, so a future-dated message never
/// waits past that.
fn may_wait(value: (Instant, u64), now: Instant, now_ms: u64) -> bool {
    now_ms.saturating_sub(value.1) <= MAX_MESSAGE_AGE_MS
        && now.saturating_duration_since(value.0) <= MAX_MESSAGE_AGE
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WakeTarget {
    device: WakeDevice,
    class: SpaceWakeTargetClass,
}

#[derive(Default)]
struct FanoutCache {
    by_route: HashMap<(RouteKey, u64), Weak<RouteEntries>>,
}

impl FanoutCache {
    fn prune(&mut self) {
        self.by_route
            .retain(|_, entries| entries.strong_count() > 0);
    }

    fn share(&mut self, route: &mut DeliveryRoute) {
        if Arc::strong_count(&route.entries) > 1 {
            return;
        }
        let mut hash = DefaultHasher::new();
        route.entries.hash(&mut hash);
        let key = (route.key.clone(), hash.finish());
        if let Some(shared) = self.by_route.get(&key).and_then(Weak::upgrade)
            && shared == route.entries
        {
            route.entries = shared;
        } else {
            self.by_route.insert(key, Arc::downgrade(&route.entries));
        }
    }
}

struct RouteCursor {
    entries: Arc<RouteEntries>,
    next: usize,
}

struct DeliveryRoute {
    key: RouteKey,
    mailbox: SpaceWakeMailboxRoute,
    entries: Arc<RouteEntries>,
    next: usize,
    following: VecDeque<RouteCursor>,
}

impl DeliveryRoute {
    fn merge(&mut self, other: Self) {
        if other.next < other.entries.len() {
            self.following.push_back(RouteCursor {
                entries: other.entries,
                next: other.next,
            });
        }
        self.following.extend(other.following);
    }

    fn seek(&mut self) -> bool {
        while self.next >= self.entries.len() {
            let Some(cursor) = self.following.pop_front() else {
                return false;
            };
            self.entries = cursor.entries;
            self.next = cursor.next;
        }
        true
    }
}

struct RouteGroup {
    route: DeliveryRoute,
    by_entry: HashMap<WakeEntry, usize>,
}

impl RouteGroup {
    fn new(mailbox: SpaceWakeMailboxRoute) -> Self {
        let key = route_key(&mailbox);
        Self {
            route: DeliveryRoute {
                key,
                mailbox,
                entries: Arc::default(),
                next: 0,
                following: VecDeque::new(),
            },
            by_entry: HashMap::new(),
        }
    }

    fn add(&mut self, entry: WakeEntry, device: WakeDevice) {
        let by_entry = &mut self.by_entry;
        let entries = Arc::make_mut(&mut self.route.entries);
        let position = *by_entry.entry(entry).or_insert_with(|| {
            let position = entries.len();
            entries.push(RoutedEntry {
                entry,
                devices: Vec::new(),
            });
            position
        });
        if let Some(routed) = entries.get_mut(position) {
            routed.devices.push(device);
        }
    }
}

#[derive(Default)]
struct RoundPhones {
    // Both denial and acceptance settle the exact route, grant and slot.
    // Only acceptance covers a device across its other routes.
    settled: HashMap<RouteKey, HashSet<WakeEntry>>,
    covered: HashSet<WakeDevice>,
    in_flight: HashMap<WakeDevice, watch::Receiver<()>>,
}

/// An in-flight frame owns its devices until the reply, failure or
/// cancellation. Dropping the sender wakes the competing route.
struct FrameClaim {
    phones: Arc<Mutex<RoundPhones>>,
    targets: Vec<WakeTarget>,
    entries: Vec<WakeEntry>,
    _settled: watch::Sender<()>,
}

impl FrameClaim {
    fn settle(&mut self, key: &RouteKey, reply: FrameReply, room: RoomId, cooldowns: &Cooldowns) {
        let mut phones = self.phones.lock().unwrap_or_else(PoisonError::into_inner);
        phones
            .settled
            .entry(key.clone())
            .or_default()
            .extend(self.entries.drain(..));
        if reply == FrameReply::Denied {
            return;
        }
        let now = Instant::now();
        let mut cooldowns = cooldowns.lock().unwrap_or_else(PoisonError::into_inner);
        for &target in &self.targets {
            phones.covered.insert(target.device);
            cooldowns.accept(room, target, now);
        }
    }
}

impl Drop for FrameClaim {
    fn drop(&mut self) {
        let mut phones = self.phones.lock().unwrap_or_else(PoisonError::into_inner);
        for target in &self.targets {
            phones.in_flight.remove(&target.device);
        }
    }
}

/// Each route has its own frame cursor. The ready queue is consumed from the
/// front and the deferred queue is ordered by the next eligible attempt.
#[derive(Default)]
struct WakeRound {
    parked: BTreeMap<(Instant, RouteKey), Vec<Interest>>,
    watches: HashSet<Watch>,
    new_watches: Vec<Watch>,
    changed: HashSet<WakeDevice>,
    ready: VecDeque<DeliveryRoute>,
    deferred: BTreeMap<(Instant, usize), DeliveryRoute>,
    deferred_keys: HashMap<RouteKey, BTreeSet<(Instant, usize)>>,
    next_deferred: usize,
    phones: Arc<Mutex<RoundPhones>>,
    rerouted: HashSet<(RouteKey, WakeEntry, WakeDevice, u32)>,
    #[cfg(test)]
    group_visits: usize,
}

#[derive(Default)]
struct Selection {
    rows: HashMap<WakeDevice, SpaceWakeWakerRegistration>,
    routes: HashSet<RouteKey>,
}

impl WakeRound {
    /// Look up just the route keys at admission. Once the route is due,
    /// expand the matching subscriptions from the current room index.
    /// Moving one phone does not advance or rewind the old frame cursor.
    fn select(
        &mut self,
        index: &DeliveryIndex,
        backoff: &RouteBackoffs,
        now: Instant,
        interests: impl Iterator<Item = Interest>,
    ) -> Selection {
        let mut requests: HashMap<RouteKey, Vec<Interest>> = HashMap::new();
        for interest in interests {
            for key in index.routes(interest) {
                requests.entry(key.clone()).or_default().push(interest);
            }
        }
        while self
            .parked
            .first_key_value()
            .is_some_and(|((due, _), _)| *due <= now)
        {
            let Some(((_, key), interests)) = self.parked.pop_first() else {
                break;
            };
            requests.entry(key).or_default().extend(interests);
        }
        let mut selected = Selection::default();
        for (key, interests) in requests {
            if let Some(due) = backoff.due(&key).filter(|due| *due > now) {
                self.new_watches.extend(
                    interests
                        .iter()
                        .map(|&interest| Watch::Parked(key.clone(), interest)),
                );
                self.parked.insert((due, key), interests);
            } else {
                index.select(&key, &interests, &mut selected.rows);
                selected.routes.insert(key);
            }
        }
        for device in self.changed.drain() {
            if let Some(row) = index.row(device) {
                selected.routes.extend(
                    row.registration
                        .stores
                        .as_slice()
                        .iter()
                        .map(|store| route_key(&store.mailbox)),
                );
                selected.rows.entry(device).or_insert_with(|| row.clone());
            }
        }
        selected
    }

    fn next_due(&self) -> Option<Instant> {
        if self.ready.is_empty() {
            self.deferred
                .keys()
                .next()
                .map(|(due, _)| *due)
                .into_iter()
                .chain(self.parked.keys().next().map(|(due, _)| *due))
                .min()
        } else {
            Some(Instant::now())
        }
    }

    fn defer(&mut self, due: Instant, route: DeliveryRoute) {
        let time = (due, self.next_deferred);
        self.next_deferred += 1;
        self.deferred_keys
            .entry(route.key.clone())
            .or_default()
            .insert(time);
        self.deferred.insert(time, route);
    }

    fn remove_deferred(&mut self, time: (Instant, usize)) -> Option<DeliveryRoute> {
        let route = self.deferred.remove(&time)?;
        if let Entry::Occupied(mut entry) = self.deferred_keys.entry(route.key.clone()) {
            entry.get_mut().remove(&time);
            if entry.get().is_empty() {
                entry.remove();
            }
        }
        Some(route)
    }

    fn next_route(&mut self, backoff: &RouteBackoffs, now: Instant) -> Option<DeliveryRoute> {
        loop {
            let mut route = if let Some(route) = self.ready.pop_front() {
                route
            } else {
                let (&time, _) = self.deferred.first_key_value()?;
                if time.0 > now {
                    return None;
                }
                self.remove_deferred(time)?
            };
            if let Some(due) = backoff.due(&route.key).filter(|due| *due > now) {
                self.defer(due, route);
                continue;
            }
            // Collect only work for the selected route. Other ready and due
            // routes keep their existing scheduling order.
            while let Some(&time) = self.deferred_keys.get(&route.key).and_then(BTreeSet::first) {
                if time.0 > now {
                    break;
                }
                let Some(other) = self.remove_deferred(time) else {
                    break;
                };
                route.merge(other);
            }
            return Some(route);
        }
    }
}

fn group_routes(
    index: &RoomRegistrationIndex,
    targets: impl IntoIterator<Item = (AccountId, SpaceWakeTargetClass, BTreeSet<DeviceId>)>,
    eligible: impl Fn(WakeTarget) -> bool,
    skip_route: impl Fn(&RouteKey) -> bool,
) -> WakeRound {
    let mut routes: Vec<RouteGroup> = Vec::new();
    let mut by_key = HashMap::new();
    let mut largest = 0;
    #[cfg(test)]
    let mut group_visits = 0;
    for (account, class, devices) in targets {
        let devices: HashSet<_> = devices.into_iter().collect();
        for row in index.rows_for(account) {
            #[cfg(test)]
            {
                group_visits += 1;
            }
            if !devices.contains(&row.device) {
                continue;
            }
            let target = WakeTarget {
                device: (account, row.device),
                class,
            };
            if !eligible(target) {
                continue;
            }
            for store in row.registration.stores.as_slice() {
                #[cfg(test)]
                {
                    group_visits += 1;
                }
                let mailbox = &store.mailbox;
                let key = route_key(mailbox);
                if skip_route(&key) {
                    continue;
                }
                let route_index = *by_key.entry(key).or_insert_with(|| {
                    let position = routes.len();
                    routes.push(RouteGroup::new(mailbox.clone()));
                    position
                });
                if let Some(group) = routes.get_mut(route_index) {
                    group.add((store.grant_id, store.slot), target.device);
                    largest = largest.max(group.route.entries.len());
                }
            }
        }
    }

    // A route's entry count cannot exceed the total. Buckets preserve
    // encounter order for ties and avoid sorting routes against each other.
    let mut buckets = Vec::new();
    buckets.resize_with(largest + 1, Vec::new);
    for group in routes {
        #[cfg(test)]
        {
            group_visits += 1;
        }
        if let Some(bucket) = buckets.get_mut(group.route.entries.len()) {
            bucket.push(group.route);
        }
    }
    WakeRound {
        ready: buckets.into_iter().rev().flatten().collect(),
        #[cfg(test)]
        group_visits,
        ..WakeRound::default()
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Dispatch {
    started: usize,
    completed: usize,
    timed_out: usize,
    failed: usize,
    unstarted: usize,
}

type FrameTargets = Vec<(WakeEntry, WakeTarget)>;

struct Replacement {
    store: SpaceWakeStore,
    target: WakeTarget,
    revision: u32,
}

#[derive(Default)]
struct FrameCheck {
    retry: FrameTargets,
    replacements: Vec<Replacement>,
}

struct RoundDispatch<F> {
    room: RoomId,
    coalesce: Cooldowns,
    phones: Arc<Mutex<RoundPhones>>,
    validate: F,
}

impl<F> RoundDispatch<F> {
    fn claim(
        &self,
        key: &RouteKey,
        entries: &mut FrameTargets,
    ) -> Result<Option<FrameClaim>, watch::Receiver<()>> {
        let mut phones = self.phones.lock().unwrap_or_else(PoisonError::into_inner);
        let coalesce = self.coalesce.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let settled = phones.settled.get(key);
        entries.retain(|&(entry, target)| {
            !settled.is_some_and(|seen| seen.contains(&entry))
                && !phones.covered.contains(&target.device)
                && !coalesce.blocks(self.room, target, now)
        });
        if entries.is_empty() {
            return Ok(None);
        }
        if let Some(wait) = entries
            .iter()
            .find_map(|&(_, target)| phones.in_flight.get(&target.device))
        {
            return Err(wait.clone());
        }

        let (settled, waiting) = watch::channel(());
        let mut targets = Vec::new();
        for &(_, target) in entries.iter() {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                phones.in_flight.entry(target.device)
            {
                entry.insert(waiting.clone());
                targets.push(target);
            }
        }
        Ok(Some(FrameClaim {
            phones: Arc::clone(&self.phones),
            targets,
            entries: entries.iter().map(|(entry, _)| *entry).collect(),
            _settled: settled,
        }))
    }
}

struct PreparedFrame {
    entries: FrameTargets,
    retry: FrameTargets,
}

struct RouteFrames<'a, F> {
    route: &'a mut DeliveryRoute,
    scope: &'a RoundDispatch<F>,
    deadline: Instant,
    end: usize,
    claim: Option<FrameClaim>,
    prepared: Option<PreparedFrame>,
    page_retry: FrameTargets,
    changes: FrameCheck,
}

impl<F> RouteFrames<'_, F>
where
    F: Fn(&SpaceWakeMailboxRoute, &mut FrameTargets) -> FrameCheck,
{
    fn check(&mut self, page: &mut PreparedFrame) {
        if page.entries.is_empty() {
            return;
        }
        let checked = (self.scope.validate)(&self.route.mailbox, &mut page.entries);
        self.changes.replacements.extend(checked.replacements);
        page.retry.extend(checked.retry);
    }

    fn next_page(&mut self) -> Option<PreparedFrame> {
        while Instant::now() < self.deadline && self.route.seek() {
            self.end = (self.route.next + MAX_SPACE_WAKE_TARGETS).min(self.route.entries.len());
            let entries = self.route.entries.get(self.route.next..self.end)?;
            let mut page = {
                let phones = self
                    .scope
                    .phones
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let settled = phones.settled.get(&self.route.key);
                let entries = entries
                    .iter()
                    .filter(|routed| !settled.is_some_and(|seen| seen.contains(&routed.entry)))
                    .flat_map(|routed| {
                        routed
                            .devices
                            .iter()
                            .copied()
                            .filter(|device| !phones.covered.contains(device))
                            .map(move |device| {
                                (
                                    routed.entry,
                                    WakeTarget {
                                        device,
                                        class: SpaceWakeTargetClass::Mention,
                                    },
                                )
                            })
                    })
                    .collect();
                PreparedFrame {
                    entries,
                    retry: Vec::new(),
                }
            };
            self.check(&mut page);
            {
                let cooldowns = self
                    .scope
                    .coalesce
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                page.entries
                    .retain(|&(_, target)| !cooldowns.blocks(self.scope.room, target, now));
            }
            if !page.entries.is_empty() {
                return Some(page);
            }
            self.changes.retry.extend(page.retry);
            self.route.next = self.end;
        }
        None
    }
}

impl<F> FrameSource for RouteFrames<'_, F>
where
    F: Fn(&SpaceWakeMailboxRoute, &mut FrameTargets) -> FrameCheck + Send + Sync,
{
    fn prepare(&mut self) -> bool {
        self.prepared = self.next_page();
        self.prepared.is_some()
    }

    async fn next(&mut self, reply: Option<FrameReply>) -> Option<Vec<WakeEntry>> {
        if let Some(reply) = reply {
            self.route.next = self.end;
            self.changes.retry.append(&mut self.page_retry);
            if let Some(mut claim) = self.claim.take() {
                claim.settle(
                    &self.route.key,
                    reply,
                    self.scope.room,
                    &self.scope.coalesce,
                );
            }
        }

        while Instant::now() < self.deadline {
            let mut page = if let Some(mut page) = self.prepared.take() {
                // Connecting may have taken long enough for an edit, a
                // registration clear or another route's reply.
                self.check(&mut page);
                page
            } else {
                self.next_page()?
            };
            match self.scope.claim(&self.route.key, &mut page.entries) {
                Ok(claim) => {
                    if let Some(claim) = claim {
                        // Until this frame settles, its cursor already retains the uncertain rows.
                        self.page_retry = page.retry;
                        self.claim = Some(claim);
                        let distinct: HashSet<_> =
                            page.entries.into_iter().map(|(entry, _)| entry).collect();
                        let mut frame: Vec<_> = distinct.into_iter().collect();
                        frame.sort_unstable();
                        return Some(frame);
                    }
                    self.changes.retry.extend(page.retry);
                    self.route.next = self.end;
                }
                Err(mut settled) => {
                    // The current page stays pending. Revalidate after the
                    // competing reply, with no locks held during the wait.
                    if timeout_at(self.deadline, settled.changed()).await.is_err() {
                        break;
                    }
                }
            }
        }
        None
    }
}

struct RouteAttempt {
    route: DeliveryRoute,
    result: DeliveryResult,
    changes: FrameCheck,
}

async fn send_route(
    mut route: DeliveryRoute,
    delivery: SpaceWakeDelivery,
    scope: Arc<
        RoundDispatch<
            impl Fn(&SpaceWakeMailboxRoute, &mut FrameTargets) -> FrameCheck + Send + Sync,
        >,
    >,
    deadline: Instant,
) -> RouteAttempt {
    let mailbox = route.mailbox.clone();
    let mut frames = RouteFrames {
        end: route.next,
        route: &mut route,
        scope: &scope,
        deadline,
        claim: None,
        prepared: None,
        page_retry: Vec::new(),
        changes: FrameCheck::default(),
    };
    let result = delivery.deliver(&mailbox, deadline, &mut frames).await;
    let changes = std::mem::take(&mut frames.changes);
    drop(frames);
    let result =
        if matches!(result, DeliveryResult::Completed | DeliveryResult::Skipped) && route.seek() {
            DeliveryResult::Yielded
        } else {
            result
        };
    RouteAttempt {
        route,
        result,
        changes,
    }
}

#[derive(Clone, Copy, Debug)]
struct RouteBackoff {
    until: Instant,
    failures: u32,
}

/// Quiet periods are looked up by route and evicted by deadline, each
/// without inspecting the other routes.
#[derive(Default)]
struct RouteBackoffs {
    by_route: HashMap<RouteKey, RouteBackoff>,
    by_deadline: BTreeSet<(Instant, RouteKey)>,
}

impl RouteBackoffs {
    fn due(&self, key: &RouteKey) -> Option<Instant> {
        self.by_route.get(key).map(|held| held.until)
    }

    fn remove(&mut self, key: &RouteKey) -> Option<RouteBackoff> {
        let held = self.by_route.remove(key)?;
        self.by_deadline.remove(&(held.until, key.clone()));
        Some(held)
    }

    fn record(&mut self, key: RouteKey, result: DeliveryResult, now: Instant) -> Option<Instant> {
        let retry_after = match result {
            DeliveryResult::Completed => {
                self.remove(&key);
                return None;
            }
            DeliveryResult::Yielded | DeliveryResult::Skipped => return None,
            DeliveryResult::Failed | DeliveryResult::TimedOut => None,
            DeliveryResult::RetryAfter(wait) => Some(wait),
        };
        let previous = self.remove(&key);
        let failures = previous
            .filter(|held| held.until + MAX_MESSAGE_AGE > now)
            .map_or(1, |held| held.failures.saturating_add(1));
        let until = now + route_backoff(failures, retry_after);
        if self.by_route.len() >= MAX_ROUTE_BACKOFF
            && let Some((_, oldest)) = self.by_deadline.pop_first()
        {
            self.by_route.remove(&oldest);
        }
        self.by_deadline.insert((until, key.clone()));
        self.by_route.insert(key, RouteBackoff { until, failures });
        Some(until)
    }
}

/// A failed route's quiet period: doubling from [`ROUTE_BACKOFF_MIN`] to
/// [`ROUTE_BACKOFF_MAX`], never shorter than what the mailbox asked for.
fn route_backoff(failures: u32, retry_after: Option<Duration>) -> Duration {
    let shift = failures.saturating_sub(1).min(4);
    let grown = ROUTE_BACKOFF_MIN.saturating_mul(1 << shift);
    grown
        .min(ROUTE_BACKOFF_MAX)
        .max(retry_after.unwrap_or_default())
}

fn index_registration(
    index: &mut DeliveryIndex,
    app: &Arc<crate::HubApp>,
    coalesce: &Cooldowns,
    row: SpaceWakeWakerRegistration,
) {
    let room = row.room;
    let device = (row.account, row.device);
    let roles = app
        .scoped_rooms()
        .space_wake_account_roles(room, row.account);
    index.set(row, roles);
    let held = coalesce.lock().unwrap_or_else(PoisonError::into_inner);
    for mention in [false, true] {
        if held.by_target.contains_key(&CooldownKey {
            room,
            device,
            mention,
        }) {
            index.selectable(device, mention, false);
        }
    }
}

/// Initial load or explicit invalidation only. A normal change updates one
/// row. Keep failed loads distinct from rooms with no registrations.
fn load_room(
    app: &Arc<crate::HubApp>,
    room_id: RoomId,
    now_ms: u64,
    coalesce: &Cooldowns,
) -> Option<DeliveryIndex> {
    let scoped = app.scoped_rooms();
    let membership = scoped.space_wake_membership_lookup(room_id)?;
    let rows = app.store().space_wake_registrations(room_id).ok()?;
    let mut index = DeliveryIndex::default();
    for row in rows {
        let Some(member) = membership(row.account) else {
            // A missing join can arrive later. Keep this row off the
            // delivery index until the membership change rebuilds it.
            continue;
        };
        if row.registration.not_after_ms <= now_ms || !member {
            let _ = app.store().clear_space_wake_registration(
                room_id,
                row.account,
                row.device,
                row.registration.revision.saturating_add(1),
            );
            continue;
        }
        index_registration(&mut index, app, coalesce, row);
    }
    Some(index)
}

/// The background pass. It wakes on every admission, registration or consent
/// change and otherwise every [`PASS_INTERVAL`].
pub struct SpaceWakerRuntime(tokio::task::JoinHandle<()>);

impl Drop for SpaceWakerRuntime {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl SpaceWakerRuntime {
    pub(crate) fn spawn(network: PushNetwork) -> Self {
        let delivery = SpaceWakeDelivery::mailbox(network.endpoint.clone());
        Self(tokio::spawn(run(SpaceWaker::new(
            std::sync::Arc::clone(&network.app),
            std::sync::Arc::clone(&network.device),
            delivery,
        ))))
    }

    pub(crate) async fn shutdown(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

async fn run(mut waker: SpaceWaker) {
    let mut ticker = tokio::time::interval(PASS_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = waker.app.sibling_wake.space_wake_changed.notified() => {}
            _ = ticker.tick() => {}
        }
        let now_ms = crate::push_registration::transport::wall_ms();
        waker.pass(now_ms).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        mailbox::ids::{GrantId, SlotId, StoreId},
        space_wake::{SpaceWakeLevel, SpaceWakeRegistration, SpaceWakeStore},
        wire::WireVersion,
    };

    fn test_waker(delivery: SpaceWakeDelivery) -> (tempfile::TempDir, SpaceWaker) {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(crate::HubApp::open(Some(dir.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("TEST P3 waker");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let (device, _) = unlocked.duplicate_vault_session().unwrap().into_parts();
        (dir, SpaceWaker::new(app, Arc::new(device), delivery))
    }

    fn room() -> RoomId {
        RoomId::from_bytes([1; 32])
    }

    fn route_key(endpoint: u8) -> RouteKey {
        (StoreId::from_bytes([9; 16]), [endpoint; 32], Vec::new())
    }

    fn wake_entry(tag: u8) -> WakeEntry {
        (
            GrantId::from_bytes([tag; 16]),
            SlotId::from_bytes([tag; 16]),
        )
    }

    fn wake_store(endpoint: u8, tag: u8) -> SpaceWakeStore {
        let (store, endpoint, relay_hint) = route_key(endpoint);
        let (grant_id, slot) = wake_entry(tag);
        SpaceWakeStore {
            mailbox: SpaceWakeMailboxRoute {
                store,
                endpoint,
                relay_hint: BoundedBytes::new(relay_hint).unwrap(),
            },
            grant_id,
            slot,
        }
    }

    fn row(
        account: AccountId,
        phone: u8,
        stores: Vec<SpaceWakeStore>,
    ) -> SpaceWakeWakerRegistration {
        SpaceWakeWakerRegistration {
            room: room(),
            account,
            device: DeviceId::from_bytes([phone; 32]),
            registration: SpaceWakeRegistration {
                version: WireVersion::new(),
                room: room(),
                stores: BoundedVec::new(stores).unwrap(),
                level: SpaceWakeLevel::MENTIONS,
                channels: BoundedVec::new(Vec::new()).unwrap(),
                revision: 1,
                issued_at_ms: 1_000,
                not_after_ms: 1_000_000,
                ext: Default::default(),
            },
        }
    }

    fn round(rows: Vec<SpaceWakeWakerRegistration>) -> WakeRound {
        let mut targets: BTreeMap<AccountId, BTreeSet<DeviceId>> = BTreeMap::new();
        for row in &rows {
            targets.entry(row.account).or_default().insert(row.device);
        }
        let index = RoomRegistrationIndex::build(rows, |_| BTreeSet::new());
        group_routes(
            &index,
            targets
                .into_iter()
                .map(|(account, devices)| (account, SpaceWakeTargetClass::Mention, devices)),
            |_| true,
            |_| false,
        )
    }

    fn wake_route(endpoint: u8, entries: u8) -> DeliveryRoute {
        let account = AccountId::from_bytes([endpoint; 32]);
        DeliveryRoute {
            key: route_key(endpoint),
            mailbox: wake_store(endpoint, 1).mailbox,
            entries: (1..=entries)
                .map(|tag| RoutedEntry {
                    entry: wake_entry(tag),
                    devices: vec![(account, DeviceId::from_bytes([tag; 32]))],
                })
                .collect::<Vec<_>>()
                .into(),
            next: 0,
            following: VecDeque::new(),
        }
    }

    async fn dispatch(waker: &mut SpaceWaker, round: &mut WakeRound) -> Dispatch {
        waker
            .deliver_round(room(), round, Instant::now() + MAX_MESSAGE_AGE, |_, _| {
                FrameCheck::default()
            })
            .await
    }

    async fn check_parallel_stores(first: Result<FrameReply, DeliveryResult>) {
        let (delivery, records) = SpaceWakeDelivery::held_reply([1; 32], first);
        let (_dir, mut waker) = test_waker(delivery);
        let account = AccountId::from_bytes([2; 32]);
        let mut round = round(vec![
            row(account, 1, vec![wake_store(1, 1), wake_store(2, 1)]),
            row(account, 2, vec![wake_store(1, 2)]),
        ]);
        let (_, before_reply) = tokio::join!(dispatch(&mut waker, &mut round), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            records.lock().unwrap().len()
        });
        assert_eq!(
            before_reply, 1,
            "a second route submitted during the first request"
        );
        let records = records.lock().unwrap();
        if first == Ok(FrameReply::Accepted) {
            assert_eq!(records.len(), 1);
        } else {
            assert_eq!(records.len(), 2);
            assert_eq!(records[1].endpoint, [2; 32]);
            assert_eq!(records[1].entries, vec![wake_entry(1)]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_parallel_stores_wait_for_acceptance() {
        check_parallel_stores(Ok(FrameReply::Accepted)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_parallel_stores_fall_back_after_failure() {
        check_parallel_stores(Err(DeliveryResult::Failed)).await;
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_parallel_stores_fall_back_after_denial() {
        check_parallel_stores(Ok(FrameReply::Denied)).await;
    }

    struct TestSpace {
        scopes: (RoomId, RoomChannelId),
        member: AccountId,
    }

    impl TestSpace {
        fn create(waker: &SpaceWaker) -> Self {
            let owner_rooms = waker.app.scoped_rooms();
            let room = owner_rooms
                .create_space(&waker.device, "TEST P3 Space", 1_000)
                .unwrap()
                .room_id;
            let channel = owner_rooms
                .create_channel(&waker.device, room, "general", 1_010)
                .unwrap();
            let member = Self::add_member(waker, (room, channel), 1_020);
            owner_rooms
                .ensure_writer_lane(&waker.device, room, channel, 1_060)
                .unwrap();
            Self {
                scopes: (room, channel),
                member,
            }
        }

        fn add_member(
            waker: &SpaceWaker,
            (room, channel): (RoomId, RoomChannelId),
            at: u64,
        ) -> AccountId {
            use hub_core::{
                room_scope::{
                    RoomScopeGenerationIdBody, RoomScopeIdBody, RoomScopeKind,
                    derive_room_scope_generation_id, derive_room_scope_id,
                },
                room_scope_frontier::{
                    build_room_scope_frontier, derive_room_scope_frontier_commitment,
                },
                room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
            };

            let (_dir, member) = test_waker(SpaceWakeDelivery::recording().0);
            let owner_rooms = waker.app.scoped_rooms();
            let member_rooms = member.app.scoped_rooms();
            let account = member
                .app
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .account_id();
            owner_rooms
                .register_account_authority(member_rooms.local_account_authority(room).unwrap());
            member_rooms
                .register_account_authority(owner_rooms.local_account_authority(room).unwrap());
            let ticket = owner_rooms
                .invite(&waker.device, room, account, at)
                .unwrap();
            let scope_id = derive_room_scope_id(&RoomScopeIdBody {
                version: WireVersion::new(),
                kind: RoomScopeKind::SPACE_GOVERNANCE,
                room_id: room,
                channel_id: None,
                subject_account_id: None,
                authority_grant_id: None,
            })
            .unwrap();
            let (manifest, _) = build_room_scope_frontier(scope_id, &[]).unwrap();
            let generation = derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
                version: WireVersion::new(),
                scope_id,
                frontier_commitment: derive_room_scope_frontier_commitment(&manifest).unwrap(),
            })
            .unwrap();
            let operations = waker
                .app
                .store()
                .room_scoped_admission_operations(scope_id, generation, 64)
                .unwrap();
            let report = member_rooms
                .import_operations(room, operations, Vec::new())
                .unwrap();
            assert!(report.rejected.is_empty(), "{report:?}");
            let request = member_rooms
                .request_join(&member.device, &ticket, at + 10)
                .unwrap();
            let acceptance = member_rooms
                .sign_target_invite_acceptance(&member.device, &ticket, request, at + 20)
                .unwrap();
            let membership_operation_id = acceptance.unsigned.operation_id;
            let report = owner_rooms
                .import_operations(room, vec![acceptance], Vec::new())
                .unwrap();
            assert!(
                report.admitted.contains(&membership_operation_id),
                "{report:?}"
            );
            owner_rooms
                .grant_channel_access(
                    &waker.device,
                    room,
                    channel,
                    RoomChannelAccessGrantee::Member {
                        account_id: account,
                        membership_operation_id,
                    },
                    RoomChannelAccessMode::READ_WRITE,
                    at + 30,
                )
                .unwrap();
            account
        }

        fn register(&self, waker: &SpaceWaker, phone: u8, endpoint: u8, revision: u32) {
            let mut row = row(self.member, phone, vec![wake_store(endpoint, phone)]);
            row.registration.room = self.scopes.0;
            row.registration.revision = revision;
            row.registration.level = SpaceWakeLevel::ALL;
            waker
                .app
                .store()
                .set_space_wake_registration(
                    self.scopes.0,
                    self.member,
                    row.device,
                    &row.registration,
                )
                .unwrap();
        }

        fn post(&self, waker: &SpaceWaker, at: u64) -> Message {
            let (room, channel) = self.scopes;
            let operation = waker
                .app
                .scoped_rooms()
                .send_text(&waker.device, room, channel, "TEST P3 post", at)
                .unwrap()
                .operation_id;
            (room, channel, operation)
        }
    }

    impl TestSpace {
        fn activate(&self, waker: &mut SpaceWaker) {
            // Stand in for the local presence session only. Admission, consent,
            // registration changes, scheduling and submission run through pass.
            waker.test_presence = Some(
                waker
                    .app
                    .store()
                    .local_identity()
                    .unwrap()
                    .unwrap()
                    .account_id(),
            );
            waker
                .app
                .scoped_rooms()
                .set_waker_spaces(BTreeSet::from([self.scopes.0]));
        }

        fn install(&self, waker: &SpaceWaker, mut row: SpaceWakeWakerRegistration) {
            row.room = self.scopes.0;
            row.registration.room = self.scopes.0;
            assert_eq!(
                waker
                    .app
                    .store()
                    .set_space_wake_registration(
                        row.room,
                        row.account,
                        row.device,
                        &row.registration,
                    )
                    .unwrap(),
                row.registration.revision
            );
            waker.app.sibling_wake.space_wake_registration_changed(
                crate::sibling_wake::SpaceWakeRegistrationChange::Set(Box::new(row)),
            );
        }

        fn mention(&self, waker: &SpaceWaker, account: AccountId, at: u64) -> Message {
            use hub_core::channel_message_payload::{TextRef, TextRefTarget};
            let (room, channel) = self.scopes;
            let sent = waker
                .app
                .scoped_rooms()
                .send_text_with_refs(
                    &waker.device,
                    room,
                    channel,
                    "@member hello",
                    &[TextRef {
                        start: 0,
                        end: 7,
                        target: TextRefTarget::Member(account),
                    }],
                    at,
                    None,
                )
                .unwrap();
            (room, channel, sent.operation_id)
        }
    }

    fn all_phone(account: AccountId, number: usize, endpoint: u8) -> SpaceWakeWakerRegistration {
        let mut id = [1; 16];
        id[..8].copy_from_slice(&(number as u64).to_be_bytes());
        let mut phone = [1; 32];
        phone[..16].copy_from_slice(&id);
        let mut store = wake_store(endpoint, 1);
        store.grant_id = GrantId::from_bytes(id);
        store.slot = SlotId::from_bytes(id);
        let mut row = row(account, 1, vec![store]);
        row.device = DeviceId::from_bytes(phone);
        row.registration.level = SpaceWakeLevel::ALL;
        row
    }

    async fn moved_during_backoff(count: usize, near_expiry: bool) {
        let (delivery, records, dials) = if near_expiry {
            SpaceWakeDelivery::scripted(
                None,
                [(
                    Duration::ZERO,
                    Err(DeliveryResult::RetryAfter(Duration::from_secs(90))),
                )],
            )
        } else {
            SpaceWakeDelivery::scripted(Some([1; 32]), [])
        };
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        for id in 1..=count {
            space.install(&waker, all_phone(space.member, id, 1));
        }
        let message = space.post(&waker, 1_100);
        waker.app.sibling_wake.space_wake_admitted(message, 1_100);
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        let now_ms = if near_expiry { 541_100 } else { 11_100 };
        waker.pass(now_ms).await;
        records.lock().unwrap().clear();
        assert!(waker.backoff.due(&route_key(1)).unwrap() > Instant::now());
        let last = waker
            .pending
            .values()
            .next()
            .unwrap()
            .round
            .as_ref()
            .unwrap()
            .deferred
            .values()
            .next()
            .unwrap()
            .entries
            .last()
            .unwrap()
            .clone();
        let mut moved = row(space.member, 1, vec![wake_store(2, 42)]);
        moved.device = last.devices[0].1;
        moved.registration.level = SpaceWakeLevel::ALL;
        moved.registration.revision = 2;
        space.install(&waker, moved);
        tokio::time::advance(Duration::from_secs(1)).await;
        waker.pass(now_ms + 1_000).await;
        let sent = records.lock().unwrap().clone();
        assert_eq!(
            sent.len(),
            1,
            "replacement must run before the old route is due"
        );
        assert_eq!(sent[0].endpoint, [2; 32]);
        assert_eq!(sent[0].entries, vec![wake_entry(42)]);
        if !near_expiry {
            assert_eq!(*dials.lock().unwrap(), vec![[1; 32], [2; 32]]);
            tokio::time::advance(ROUTE_BACKOFF_MIN).await;
            waker.pass(now_ms + 31_000).await;
            assert_eq!(records.lock().unwrap().len(), 1);
        }
        tokio::time::advance(MAX_MESSAGE_AGE).await;
        waker.pass(now_ms + 631_000).await;
        assert!(waker.pending.is_empty());
        assert!(waker.waiting.by_room.is_empty());
        assert_eq!(records.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_move_behind_a_dead_first_page() {
        moved_during_backoff(MAX_SPACE_WAKE_TARGETS + 1, false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_move_before_the_original_expiry() {
        moved_during_backoff(1, true).await;
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_review_rebuild_during_an_earlier_delivery_moves_the_current_phone() {
        let (delivery, records, dials) = SpaceWakeDelivery::scripted(
            None,
            [(Duration::from_millis(100), Ok(FrameReply::Accepted))],
        );
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        let other = TestSpace::add_member(&waker, space.scopes, 1_100);
        space.activate(&mut waker);
        let room = space.scopes.0;
        space.install(&waker, row(space.member, 1, vec![wake_store(1, 1)]));
        space.install(&waker, row(other, 3, vec![wake_store(3, 3)]));
        waker
            .backoff
            .record(route_key(1), DeliveryResult::Failed, Instant::now());

        let waiting = space.mention(&waker, space.member, 2_000);
        waker.app.sibling_wake.space_wake_admitted(waiting, 2_000);
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        waker.pass(12_000).await;
        assert_eq!(waker.pending.len(), 1);
        assert!(records.lock().unwrap().is_empty());

        // This post is due at 20 s, before the first post's 30 s retry.
        let earlier = space.mention(&waker, other, 12_000);
        waker.app.sibling_wake.space_wake_admitted(earlier, 12_000);
        tokio::time::advance(ROUTE_BACKOFF_MIN - SIBLING_WAKE_DELAY).await;
        let app = Arc::clone(&waker.app);
        tokio::join!(waker.pass(32_000), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(*dials.lock().unwrap(), vec![[3; 32]]);
            let mut moved = row(space.member, 1, vec![wake_store(2, 2)]);
            moved.room = room;
            moved.registration.room = room;
            moved.registration.revision = 2;
            assert_eq!(
                app.store()
                    .set_space_wake_registration(
                        room,
                        moved.account,
                        moved.device,
                        &moved.registration,
                    )
                    .unwrap(),
                2
            );
            app.sibling_wake.space_wake_registration_changed(
                crate::sibling_wake::SpaceWakeRegistrationChange::Set(Box::new(moved)),
            );
            app.sibling_wake.space_wake_registration_rebuild(room);
        });
        assert_eq!(*dials.lock().unwrap(), vec![[3; 32], [2; 32]]);
        // The queued Set is consumed on the next pass and must not replay B.
        waker.pass(32_200).await;
        assert!(waker.pending.is_empty());
        assert!(waker.waiting.by_room.is_empty());
        let sent = records.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].endpoint, [2; 32]);
        assert_eq!(sent[1].entries, vec![wake_entry(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_review_failed_governance_load_keeps_registrations_for_retry() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        let room = space.scopes.0;
        space.register(&waker, 1, 1, 1);
        space.register(&waker, 2, 1, 1);
        let message = space.post(&waker, 1_100);
        let before = waker.app.store().space_wake_registrations(room).unwrap();
        assert_eq!(before.len(), 2);
        waker
            .app
            .scoped_rooms()
            .fail_next_wake_governance_read(room);
        let mut round = None;
        let start = Instant::now();
        let expiry = start + MAX_MESSAGE_AGE;
        let retry = waker
            .wake_due(message, 11_100, start, expiry, &mut round)
            .await;
        assert_eq!(
            waker.app.store().space_wake_registrations(room).unwrap(),
            before
        );
        assert_eq!(retry, Some(start + PASS_INTERVAL));
        assert!(records.lock().unwrap().is_empty());
        tokio::time::advance(PASS_INTERVAL).await;
        assert!(
            waker
                .wake_due(message, 16_100, Instant::now(), expiry, &mut round)
                .await
                .is_none()
        );
        let sent = records.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].entries, vec![wake_entry(1), wake_entry(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_review_unknown_local_membership_keeps_the_whole_room() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        let room = space.scopes.0;
        space.register(&waker, 1, 1, 1);
        space.register(&waker, 2, 1, 1);
        let message = space.post(&waker, 1_100);
        waker.app.sibling_wake.space_wake_admitted(message, 1_100);
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        waker
            .app
            .scoped_rooms()
            .fail_next_wake_governance_read(room);
        waker.pass(11_100).await;
        assert_eq!(
            waker
                .app
                .store()
                .space_wake_registrations(room)
                .unwrap()
                .len(),
            2
        );
        assert!(records.lock().unwrap().is_empty());
        tokio::time::advance(PASS_INTERVAL).await;
        waker.pass(16_100).await;
        assert!(waker.pending.is_empty());
        let sent = records.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].entries, vec![wake_entry(1), wake_entry(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_parked_work_survives_a_registration_index_rebuild() {
        let (delivery, records, dials) = SpaceWakeDelivery::scripted(None, []);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        space.install(&waker, all_phone(space.member, 1, 1));
        waker.backoff.record(
            route_key(1),
            DeliveryResult::RetryAfter(MAX_MESSAGE_AGE),
            Instant::now(),
        );
        let message = space.post(&waker, 1_100);
        waker.app.sibling_wake.space_wake_admitted(message, 1_100);
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        waker.pass(11_100).await;
        assert_eq!(waker.pending.len(), 1);
        let mut moved = all_phone(space.member, 1, 2);
        moved.registration.revision = 2;
        space.install(&waker, moved);
        // Overflow of the notification queue leaves only a room invalidation.
        waker
            .app
            .sibling_wake
            .take_space_wake_registration_changes();
        waker
            .app
            .sibling_wake
            .space_wake_registration_rebuild(space.scopes.0);
        waker.pass(11_101).await;
        assert_eq!(*dials.lock().unwrap(), vec![[2; 32]]);
        assert_eq!(records.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_expired_parked_posts_release_their_subscriptions() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        waker.backoff.record(
            route_key(1),
            DeliveryResult::RetryAfter(MAX_MESSAGE_AGE),
            Instant::now(),
        );
        for id in 1..=8 {
            space.install(&waker, all_phone(space.member, id, 1));
            let at = 1_100 + id as u64;
            let message = space.post(&waker, at);
            waker.app.sibling_wake.space_wake_admitted(message, at);
            tokio::time::advance(SIBLING_WAKE_DELAY).await;
            waker.pass(501_100 + id as u64 * 10_000).await;
        }
        assert_eq!(waker.pending.len(), 8);
        tokio::time::advance(Duration::from_secs(110)).await;
        waker.pass(691_100).await;
        assert!(waker.pending.is_empty());
        assert!(waker.waiting.by_room.is_empty());
        assert!(waker.queued.is_empty());
        assert!(records.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_removing_a_fallback_does_not_replay_a_denial() {
        let (delivery, records) = SpaceWakeDelivery::replies([([2; 32], Ok(FrameReply::Denied))]);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        let mut registration = row(space.member, 1, vec![wake_store(1, 1), wake_store(2, 2)]);
        registration.registration.level = SpaceWakeLevel::ALL;
        space.install(&waker, registration.clone());
        let message = space.post(&waker, 1_100);
        waker.app.sibling_wake.space_wake_admitted(message, 1_100);
        waker
            .backoff
            .record(route_key(1), DeliveryResult::Failed, Instant::now());
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        waker.pass(11_100).await;
        assert_eq!(records.lock().unwrap().len(), 1);
        assert!(waker.coalesce.lock().unwrap().by_target.is_empty());
        registration.registration.stores = BoundedVec::new(vec![wake_store(2, 2)]).unwrap();
        registration.registration.revision = 2;
        space.install(&waker, registration);
        waker.pass(11_101).await;
        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        waker.pass(41_100).await;
        assert_eq!(
            records.lock().unwrap().len(),
            1,
            "denied grant and slot replayed"
        );
        assert!(waker.coalesce.lock().unwrap().by_target.is_empty());
        let fresh = space.post(&waker, 41_200);
        waker.app.sibling_wake.space_wake_admitted(fresh, 41_200);
        tokio::time::advance(SIBLING_WAKE_DELAY).await;
        waker.pass(51_200).await;
        assert_eq!(records.lock().unwrap().len(), 2);
        assert_eq!(waker.coalesce.lock().unwrap().by_target.len(), 1);
    }

    fn retained(waker: &SpaceWaker) -> (usize, usize) {
        let mut buffers = HashSet::new();
        let mut lookups = 0;
        let mut entries = 0;
        for round in waker.pending.values().filter_map(|p| p.round.as_ref()) {
            lookups += round.parked.len();
            entries += round.parked.values().map(Vec::len).sum::<usize>();
            for route in round.ready.iter().chain(round.deferred.values()) {
                for batch in std::iter::once(&route.entries)
                    .chain(route.following.iter().map(|c| &c.entries))
                {
                    if buffers.insert(Arc::as_ptr(batch)) {
                        entries += batch.iter().map(|e| e.devices.len()).sum::<usize>();
                    }
                }
            }
        }
        (buffers.len() + lookups, entries)
    }

    async fn blocked_cost(n: usize, sparse: bool) -> (usize, usize, usize, usize, usize) {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.activate(&mut waker);
        // A separate reachable mailbox prevents a room-wide shortcut.
        space.install(&waker, row(space.member, 250, vec![wake_store(2, 250)]));
        let mut accounts = Vec::new();
        let other = TestSpace::add_member(&waker, space.scopes, 1_100);
        if sparse {
            for id in 1..=n {
                let account = if id == 1 {
                    other
                } else {
                    TestSpace::add_member(&waker, space.scopes, 1_100 + id as u64 * 50)
                };
                accounts.push(account);
                let mut phone = all_phone(account, id, 1);
                phone.registration.level = SpaceWakeLevel::MENTIONS;
                space.install(&waker, phone);
            }
        }
        let start = Instant::now();
        waker.backoff.record(
            route_key(1),
            DeliveryResult::RetryAfter(ROUTE_BACKOFF_MAX),
            start,
        );
        let mut peak = (0, 0);
        for id in 1..=n {
            let at = 2_000 + elapsed_ms(start, Instant::now());
            let message = if sparse {
                space.mention(&waker, accounts[id - 1], at)
            } else {
                space.install(&waker, all_phone(other, id, 1));
                space.post(&waker, at)
            };
            waker.app.sibling_wake.space_wake_admitted(message, at);
            tokio::time::advance(SIBLING_WAKE_DELAY).await;
            waker.pass(at + 10_000).await;
            assert_eq!(waker.pending.len(), id);
            let (buffers, entries) = retained(&waker);
            peak = (peak.0.max(buffers), peak.1.max(entries));
        }
        assert!(records.lock().unwrap().is_empty());
        tokio::time::advance(ROUTE_BACKOFF_MAX).await;
        waker.pass(2_000 + elapsed_ms(start, Instant::now())).await;
        assert!(waker.pending.is_empty());
        assert!(waker.waiting.by_room.is_empty());
        assert_eq!(waker.peak_expansion, (1, if sparse { 1 } else { n }));
        let reads = waker
            .registration_reads
            .load(std::sync::atomic::Ordering::Relaxed);
        let visits = waker.rooms[&space.scopes.0].examined();
        let mut sent = HashSet::new();
        let mut bytes = 0;
        for record in records.lock().unwrap().iter() {
            assert_eq!(record.endpoint, [1; 32]);
            for entry in &record.entries {
                assert!(sent.insert(*entry));
            }
            bytes +=
                hub_core::codec::encode_canonical_body(&hub_core::mailbox::requests::SpaceWake {
                    entries: BoundedVec::new(record.entries.clone()).unwrap(),
                    ext: Default::default(),
                })
                .unwrap()
                .len();
        }
        assert_eq!(sent.len(), n);
        eprintln!(
            "sparse={sparse} n={n} reads={reads} visits={visits} peak_buffers={} peak_entries={} peak_expansion={:?} bytes={bytes}",
            peak.0, peak.1, waker.peak_expansion
        );
        // After the quiet window the phones are selectable again.
        tokio::time::advance(MAX_MESSAGE_AGE).await;
        waker.pass(2_000 + elapsed_ms(start, Instant::now())).await;
        assert!(waker.coalesce.lock().unwrap().by_target.is_empty());
        let interest = if sparse {
            Interest::Member(accounts[0])
        } else {
            Interest::All
        };
        assert_eq!(waker.rooms[&space.scopes.0].routes(interest).count(), 1);
        (reads, visits, peak.0, peak.1, bytes)
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_single_mentions_read_only_the_selected_phone() {
        let small = blocked_cost(4, true).await;
        let large = blocked_cost(8, true).await;
        assert!(
            small.0 <= 8 && large.0 <= 16,
            "reads: {small:?} -> {large:?}"
        );
        assert!(large.1 <= 2 * small.1 && large.4 <= 2 * small.4);
        assert!(large.2 <= 8 && large.3 <= 8);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_takeover_interleaved_registrations_do_not_pin_old_memberships() {
        let small = blocked_cost(8, false).await;
        let large = blocked_cost(16, false).await;
        assert!(
            small.3 <= 8 && large.3 <= 16,
            "retained: {small:?} -> {large:?}"
        );
        assert!(large.0 <= 2 * small.0 && large.1 <= 2 * small.1);
        assert!(large.2 <= 16 && large.4 <= 2 * small.4);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_clear_during_dial_skips_only_the_cleared_phone() {
        let (delivery, records) =
            SpaceWakeDelivery::delayed([([1; 32], Duration::from_millis(100))]);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.register(&waker, 1, 1, 1);
        space.register(&waker, 2, 1, 1);
        let message = space.post(&waker, 1_100);
        let app = Arc::clone(&waker.app);
        let now = Instant::now();
        tokio::join!(waker.wake_message(message, 1_100, 11_100, now), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            app.store()
                .clear_space_wake_registration(
                    space.scopes.0,
                    space.member,
                    DeviceId::from_bytes([1; 32]),
                    2,
                )
                .unwrap();
        });
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].entries, vec![wake_entry(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_retry_follows_a_changed_endpoint() {
        let (delivery, records) =
            SpaceWakeDelivery::replies([([1; 32], Err(DeliveryResult::Failed))]);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.register(&waker, 1, 1, 1);
        let message = space.post(&waker, 1_100);
        let now = Instant::now();
        let expires = now + MAX_MESSAGE_AGE;
        let mut pending = None;
        assert!(
            waker
                .wake_due(message, 11_100, now, expires, &mut pending)
                .await
                .is_some()
        );
        space.register(&waker, 1, 2, 2);
        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        waker
            .wake_due(message, 41_100, Instant::now(), expires, &mut pending)
            .await;
        let records = records.lock().unwrap();
        assert_eq!(
            records
                .iter()
                .map(|record| record.endpoint)
                .collect::<Vec<_>>(),
            vec![[1; 32], [2; 32]]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_blocked_posts_do_not_retain_duplicate_fanout() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        for count in [8_u8, 16] {
            for phone in 1..=count {
                space.register(&waker, phone, 1, u32::from(count));
            }
            waker.rooms.clear();
            let now = Instant::now();
            let expires = now + MAX_MESSAGE_AGE;
            waker
                .backoff
                .record(route_key(1), DeliveryResult::Failed, now);
            let mut waiting = Vec::new();
            for post in 0..count {
                let at = 1_100 + u64::from(count) * 10 + u64::from(post);
                let message = space.post(&waker, at);
                let mut pending = None;
                assert!(
                    waker
                        .wake_due(message, at + 10_000, now, expires, &mut pending)
                        .await
                        .is_some()
                );
                waiting.push((message, at, pending));
            }
            let entries: usize = waiting
                .iter()
                .filter_map(|(_, _, round)| round.as_ref())
                .flat_map(|round| round.deferred.values())
                .map(|route| route.entries.len())
                .sum();
            assert!(
                entries <= usize::from(count),
                "{count} blocked posts held {entries} target entries"
            );
            assert!(records.lock().unwrap().is_empty());
            waker.backoff = RouteBackoffs::default();
            tokio::time::advance(ROUTE_BACKOFF_MAX).await;
            for (message, at, mut pending) in waiting {
                assert!(
                    waker
                        .wake_due(message, at + 310_000, Instant::now(), expires, &mut pending)
                        .await
                        .is_none()
                );
            }
            let sent: Vec<_> = records
                .lock()
                .unwrap()
                .drain(..)
                .flat_map(|record| record.entries)
                .collect();
            assert_eq!(sent, (1..=count).map(wake_entry).collect::<Vec<_>>());
            waker.coalesce = Cooldowns::default();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_temporary_registration_read_failure_leaves_phone_due() {
        let (delivery, records) =
            SpaceWakeDelivery::replies([([1; 32], Err(DeliveryResult::Failed))]);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.register(&waker, 1, 1, 1);
        let message = space.post(&waker, 1_100);
        let now = Instant::now();
        let expires = now + MAX_MESSAGE_AGE;
        let mut pending = None;
        assert!(
            waker
                .wake_due(message, 11_100, now, expires, &mut pending)
                .await
                .is_some()
        );

        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        waker
            .registration_read_fault
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            waker
                .wake_due(message, 41_100, Instant::now(), expires, &mut pending)
                .await
                .is_some()
        );
        assert_eq!(records.lock().unwrap().len(), 1);

        tokio::time::advance(PASS_INTERVAL).await;
        assert!(
            waker
                .wake_due(message, 46_100, Instant::now(), expires, &mut pending)
                .await
                .is_none()
        );
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].entries, vec![wake_entry(1)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_review_mixed_rounds_share_the_blocked_route_membership() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        for phone in 1..=16 {
            space.register(&waker, phone, 1, 1);
        }
        space.register(&waker, 17, 2, 1);
        let now = Instant::now();
        let expires = now + MAX_MESSAGE_AGE;
        waker
            .backoff
            .record(route_key(1), DeliveryResult::Failed, now);
        let mut waiting = Vec::new();
        for at in 1_100..1_116 {
            let message = space.post(&waker, at);
            let mut pending = None;
            assert!(
                waker
                    .wake_due(message, at + 10_000, now, expires, &mut pending)
                    .await
                    .is_some()
            );
            waiting.push(pending.unwrap());
        }
        let payloads: HashSet<_> = waiting
            .iter()
            .flat_map(|round| round.deferred.values())
            .map(|route| Arc::as_ptr(&route.entries))
            .collect();
        assert!(payloads.is_empty());
        assert!(waiting.iter().all(|round| round.parked.len() == 1));
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoint, [2; 32]);
        assert_eq!(records[0].entries, vec![wake_entry(17)]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_round2_dead_dial_follows_replacement() {
        let (delivery, records, dials) = SpaceWakeDelivery::scripted(Some([1; 32]), []);
        let (_dir, mut waker) = test_waker(delivery);
        let space = TestSpace::create(&waker);
        space.register(&waker, 1, 1, 1);
        let message = space.post(&waker, 1_100);
        let start = Instant::now();
        let expires = start + MAX_MESSAGE_AGE;
        let mut pending = None;
        assert!(
            waker
                .wake_due(message, 11_100, start, expires, &mut pending)
                .await
                .is_some()
        );

        space.register(&waker, 1, 2, 2);
        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        let now = Instant::now();
        assert!(
            waker
                .wake_due(
                    message,
                    11_100 + elapsed_ms(start, now),
                    now,
                    expires,
                    &mut pending
                )
                .await
                .is_none()
        );
        assert!(Instant::now() < expires);
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoint, [2; 32]);
        assert_eq!(records[0].entries, vec![wake_entry(1)]);
        assert_eq!(*dials.lock().unwrap(), vec![[1; 32], [2; 32]]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3_round2_covered_fallback_stops_dead_dials() {
        let (delivery, records, dials) = SpaceWakeDelivery::scripted(Some([1; 32]), []);
        let (_dir, mut waker) = test_waker(delivery);
        let account = AccountId::from_bytes([3; 32]);
        let mut round = round(vec![row(
            account,
            1,
            vec![wake_store(1, 1), wake_store(2, 1)],
        )]);
        dispatch(&mut waker, &mut round).await;
        assert_eq!(records.lock().unwrap().len(), 1);
        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        dispatch(&mut waker, &mut round).await;
        assert_eq!(
            dials
                .lock()
                .unwrap()
                .iter()
                .filter(|&&endpoint| endpoint == [1; 32])
                .count(),
            1
        );
        assert!(round.next_due().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn p3_round2_mixed_mentions_share_blocked_fanout_at_both_scales() {
        use hub_core::channel_message_payload::{TextRef, TextRefTarget};

        for count in [4_u8, 8] {
            let (delivery, records, _) = SpaceWakeDelivery::scripted(None, []);
            let (_dir, mut waker) = test_waker(delivery);
            let space = TestSpace::create(&waker);
            space.register(&waker, 250, 2, 1);
            let mut blocked = Vec::new();
            for phone in 1..=count {
                let member =
                    TestSpace::add_member(&waker, space.scopes, 1_100 + u64::from(phone) * 50);
                TestSpace {
                    scopes: space.scopes,
                    member,
                }
                .register(&waker, phone, 1, 1);
                blocked.push(member);
            }
            let start = Instant::now();
            let expires = start + MAX_MESSAGE_AGE;
            waker
                .backoff
                .record(route_key(1), DeliveryResult::Failed, start);

            let mut waiting = Vec::new();
            for (post, account) in blocked.into_iter().enumerate() {
                let (room, channel) = space.scopes;
                let at = 2_000 + post as u64;
                let sent = waker
                    .app
                    .scoped_rooms()
                    .send_text_with_refs(
                        &waker.device,
                        room,
                        channel,
                        "@member hello",
                        &[TextRef {
                            start: 0,
                            end: 7,
                            target: TextRefTarget::Member(account),
                        }],
                        at,
                        None,
                    )
                    .unwrap();
                let message = (room, channel, sent.operation_id);
                let mut pending = None;
                assert!(
                    waker
                        .wake_due(message, at + 10_000, start, expires, &mut pending)
                        .await
                        .is_some()
                );
                waiting.push((message, at, pending));
            }
            let mut buffers = HashSet::new();
            let mut targets = 0;
            for (_, _, round) in &waiting {
                for route in round.iter().flat_map(|round| round.deferred.values()) {
                    if buffers.insert(Arc::as_ptr(&route.entries)) {
                        targets += route.entries.len();
                    }
                }
            }
            assert!(
                buffers.len() <= 1,
                "{count} posts retained {} route buffers",
                buffers.len()
            );
            assert!(
                targets <= usize::from(count),
                "{count} blocked phones retained {targets} route targets"
            );
            assert_eq!(records.lock().unwrap().len(), 1);
            tokio::time::advance(ROUTE_BACKOFF_MIN).await;
            for (message, at, mut pending) in waiting {
                let now = Instant::now();
                assert!(
                    waker
                        .wake_due(
                            message,
                            at + 10_000 + elapsed_ms(start, now),
                            now,
                            expires,
                            &mut pending
                        )
                        .await
                        .is_none()
                );
            }
            let records = records.lock().unwrap();
            let mut sent = HashMap::new();
            for frame in records.iter().filter(|frame| frame.endpoint == [1; 32]) {
                for &entry in &frame.entries {
                    *sent.entry(entry).or_insert(0) += 1;
                }
            }
            assert_eq!(sent.len(), usize::from(count));
            assert!(sent.values().all(|&attempts| attempts == 2), "{sent:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn p3_round2_same_route_retries_keep_the_server_delay() {
        let delay = Duration::from_secs(90);
        let (delivery, records, dials) = SpaceWakeDelivery::scripted(
            None,
            [
                (Duration::ZERO, Ok(FrameReply::Accepted)),
                (Duration::ZERO, Err(DeliveryResult::Failed)),
                (
                    Duration::from_millis(40),
                    Err(DeliveryResult::RetryAfter(delay)),
                ),
                (Duration::from_millis(100), Ok(FrameReply::Accepted)),
            ],
        );
        let (_dir, mut waker) = test_waker(delivery);
        let mut route = wake_route(1, 0);
        for id in 0..=MAX_SPACE_WAKE_TARGETS {
            let mut bytes = [1; 16];
            bytes[..8].copy_from_slice(&(id as u64).to_be_bytes());
            let mut phone = [1; 32];
            phone[..16].copy_from_slice(&bytes);
            Arc::make_mut(&mut route.entries).push(RoutedEntry {
                entry: (GrantId::from_bytes(bytes), SlotId::from_bytes(bytes)),
                devices: vec![(AccountId::from_bytes([8; 32]), DeviceId::from_bytes(phone))],
            });
        }
        let mut round = WakeRound {
            ready: VecDeque::from([route]),
            ..WakeRound::default()
        };
        let fault = std::sync::atomic::AtomicBool::new(true);
        let expires = Instant::now() + MAX_MESSAGE_AGE;
        waker
            .deliver_round(room(), &mut round, expires, move |_, entries| {
                let mut check = FrameCheck::default();
                if fault.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    check.retry.push(entries.remove(0));
                }
                check
            })
            .await;
        {
            let records = records.lock().unwrap();
            assert_eq!(records[0].entries.len(), 255);
            assert_eq!(records[1].entries.len(), 1);
        }
        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        waker
            .deliver_round(room(), &mut round, expires, |_, _| FrameCheck::default())
            .await;
        let now = Instant::now();
        assert!(
            waker
                .backoff
                .due(&route_key(1))
                .is_some_and(|until| until >= now + delay)
        );
        let fresh = wake_route(1, 2);
        let mut fresh = WakeRound {
            ready: VecDeque::from([fresh]),
            ..WakeRound::default()
        };
        waker
            .deliver_round(room(), &mut fresh, expires, |_, _| FrameCheck::default())
            .await;
        assert_eq!(dials.lock().unwrap().len(), 2);
        assert_eq!(records.lock().unwrap().len(), 3);
        tokio::time::advance(delay).await;
        waker
            .deliver_round(room(), &mut round, expires, |_, _| FrameCheck::default())
            .await;
        assert!(round.next_due().is_none());
        let records = records.lock().unwrap();
        assert_eq!(
            records[3..]
                .iter()
                .map(|frame| frame.entries.len())
                .sum::<usize>(),
            2
        );
    }

    #[tokio::test(start_paused = true)]
    async fn waker_003_deadline_leaves_unstarted_phone_due() {
        let (delivery, records) = SpaceWakeDelivery::delayed(
            (1..=4).map(|endpoint| ([endpoint; 32], Duration::from_secs(5))),
        );
        let (_dir, mut waker) = test_waker(delivery);
        let account = AccountId::from_bytes([2; 32]);
        let mut round = round(
            (1_u8..=9)
                .map(|phone| {
                    let endpoint = if phone == 9 { 9 } else { phone.div_ceil(2) };
                    row(account, phone, vec![wake_store(endpoint, phone)])
                })
                .collect(),
        );

        assert_eq!(
            dispatch(&mut waker, &mut round).await,
            Dispatch {
                started: 4,
                timed_out: 4,
                unstarted: 1,
                ..Dispatch::default()
            }
        );
        assert!(round.next_due().is_some_and(|due| due <= Instant::now()));
        assert!(records.lock().unwrap().is_empty());
        assert!(waker.backoff.due(&route_key(9)).is_none());
        assert!(waker.coalesce.lock().unwrap().by_target.is_empty());

        let report = dispatch(&mut waker, &mut round).await;
        assert_eq!(report.started, 1);
        assert_eq!(report.completed, 1);
        {
            let records = records.lock().unwrap();
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].endpoint, [9; 32]);
            assert_eq!(records[0].entries, vec![wake_entry(9)]);
        }
        assert!(waker.coalesce.lock().unwrap().blocks(
            room(),
            WakeTarget {
                device: (account, DeviceId::from_bytes([9; 32])),
                class: SpaceWakeTargetClass::Mention,
            },
            Instant::now()
        ));
        assert!(round.next_due().is_some_and(|due| due > Instant::now()));
    }

    #[test]
    fn waker_003_grouping_visits_grow_with_accounts_and_routes() {
        for count in [96_u8, 192] {
            let round = round(
                (1..=count)
                    .map(|tag| {
                        row(
                            AccountId::from_bytes([tag; 32]),
                            tag,
                            vec![wake_store(tag, tag)],
                        )
                    })
                    .collect(),
            );
            assert_eq!(round.ready.len(), usize::from(count));
            assert_eq!(round.group_visits, usize::from(count) * 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waker_003_an_accepted_frame_skips_that_phone_on_a_queued_route() {
        let (delivery, records) = SpaceWakeDelivery::delayed(
            (1..=4).map(|endpoint| ([endpoint; 32], Duration::from_secs(5))),
        );
        let (_dir, mut waker) = test_waker(delivery);
        let account = AccountId::from_bytes([2; 32]);
        let mut rows = vec![
            row(account, 1, vec![wake_store(8, 1), wake_store(9, 1)]),
            row(account, 2, vec![wake_store(8, 2)]),
            row(account, 3, vec![wake_store(8, 3)]),
        ];
        rows.extend(
            (4..=11).map(|phone| row(account, phone, vec![wake_store(phone / 2 - 1, phone)])),
        );
        let mut round = round(rows);
        let first = dispatch(&mut waker, &mut round).await;
        assert_eq!(first.completed, 1);
        assert_eq!(first.unstarted, 1);
        assert_eq!(records.lock().unwrap()[0].endpoint, [8; 32]);

        let second = dispatch(&mut waker, &mut round).await;
        assert_eq!(second.completed, 1);
        assert_eq!(records.lock().unwrap().len(), 1);
    }

    #[test]
    fn waker_003_largest_route_counts_only_due_targets() {
        let account = AccountId::from_bytes([2; 32]);
        let rows: Vec<_> = (1..=5)
            .map(|phone| {
                let endpoint = if phone <= 3 { 1 } else { 2 };
                row(account, phone, vec![wake_store(endpoint, phone)])
            })
            .collect();
        let devices = rows.iter().map(|row| row.device).collect();
        let index = RoomRegistrationIndex::build(rows, |_| BTreeSet::new());
        let mut coalesce = DeviceCooldowns::default();
        let now = Instant::now();
        for phone in 1..=2 {
            coalesce.accept(
                room(),
                WakeTarget {
                    device: (account, DeviceId::from_bytes([phone; 32])),
                    class: SpaceWakeTargetClass::Mention,
                },
                now,
            );
        }
        let round = group_routes(
            &index,
            [(account, SpaceWakeTargetClass::Mention, devices)],
            |target| !coalesce.blocks(room(), target, now),
            |_| false,
        );
        assert_eq!(round.ready.front().unwrap().key, route_key(2));
        assert_eq!(round.ready.back().unwrap().entries.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn waker_003_partial_route_retries_from_the_unanswered_frame() {
        let endpoint = 1;
        let (delivery, records) = SpaceWakeDelivery::replies([
            ([endpoint; 32], Ok(FrameReply::Accepted)),
            ([endpoint; 32], Err(DeliveryResult::Failed)),
        ]);
        let (_dir, mut waker) = test_waker(delivery);
        let mut route = wake_route(endpoint, 0);
        let account = AccountId::from_bytes([2; 32]);
        for id in 0..=MAX_SPACE_WAKE_TARGETS {
            let mut bytes = [1; 16];
            bytes[..8].copy_from_slice(&(id as u64).to_be_bytes());
            let mut phone = [1; 32];
            phone[..16].copy_from_slice(&bytes);
            Arc::make_mut(&mut route.entries).push(RoutedEntry {
                entry: (GrantId::from_bytes(bytes), SlotId::from_bytes(bytes)),
                devices: vec![(account, DeviceId::from_bytes(phone))],
            });
        }
        let mut round = WakeRound {
            ready: VecDeque::from([route]),
            ..WakeRound::default()
        };

        let first = dispatch(&mut waker, &mut round).await;
        assert_eq!(first.failed, 1);
        let retry = &round.deferred.first_key_value().unwrap().1;
        assert_eq!(retry.next, MAX_SPACE_WAKE_TARGETS);
        assert_eq!(
            round.phones.lock().unwrap().covered.len(),
            MAX_SPACE_WAKE_TARGETS
        );

        tokio::time::advance(ROUTE_BACKOFF_MIN).await;
        let second = dispatch(&mut waker, &mut round).await;
        assert_eq!(second.completed, 1);
        assert!(round.next_due().is_none());
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].entries.len(), MAX_SPACE_WAKE_TARGETS);
        assert_eq!(records[1].entries.len(), 1);
        assert_eq!(records[1].entries, records[2].entries);
    }

    #[tokio::test(start_paused = true)]
    async fn one_member_with_two_phones_gets_both_slots_in_one_frame() {
        let (delivery, records) = SpaceWakeDelivery::recording();
        let (_dir, mut waker) = test_waker(delivery);
        let account = AccountId::from_bytes([4; 32]);
        let mut round = round(vec![
            row(account, 1, vec![wake_store(2, 1)]),
            row(account, 2, vec![wake_store(2, 2)]),
        ]);
        dispatch(&mut waker, &mut round).await;
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].entries, vec![wake_entry(1), wake_entry(2)]);
    }

    #[tokio::test(start_paused = true)]
    async fn two_dead_routes_do_not_delay_a_live_one() {
        let (delivery, records) = SpaceWakeDelivery::delayed([
            ([1; 32], Duration::from_secs(5)),
            ([2; 32], Duration::from_secs(5)),
        ]);
        let (_dir, mut waker) = test_waker(delivery);
        let mut round = WakeRound {
            ready: (1..=3).map(|endpoint| wake_route(endpoint, 1)).collect(),
            ..WakeRound::default()
        };
        let began = Instant::now();
        let report = dispatch(&mut waker, &mut round).await;
        assert!(began.elapsed() < Duration::from_secs(2));
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoint, [3; 32]);
        assert_eq!(report.completed, 1);
        assert_eq!(report.timed_out, 2);
    }

    #[test]
    fn route_backoff_doubles_caps_and_honours_retry_after() {
        assert_eq!(route_backoff(1, None), Duration::from_secs(30));
        assert_eq!(route_backoff(2, None), Duration::from_secs(60));
        assert_eq!(route_backoff(9, None), Duration::from_secs(5 * 60));
        assert_eq!(
            route_backoff(1, Some(Duration::from_secs(120))),
            Duration::from_secs(120)
        );
    }

    #[test]
    fn a_mention_and_all_use_their_own_windows() {
        let now = Instant::now();
        let mut held = DeviceCooldowns::default();
        let mut target = WakeTarget {
            device: (
                AccountId::from_bytes([1; 32]),
                DeviceId::from_bytes([1; 32]),
            ),
            class: SpaceWakeTargetClass::Mention,
        };
        held.accept(room(), target, now);
        assert!(held.blocks(room(), target, now));
        target.class = SpaceWakeTargetClass::All;
        assert!(!held.blocks(room(), target, now));
        held.prune(now + MENTION_COALESCE);
        assert!(held.by_target.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_denied_delivery_leaves_the_route_ready() {
        let (delivery, records) = SpaceWakeDelivery::replies([([1; 32], Ok(FrameReply::Denied))]);
        let (_dir, mut waker) = test_waker(delivery);
        let mut round = WakeRound {
            ready: VecDeque::from([wake_route(1, 1)]),
            ..WakeRound::default()
        };
        let report = dispatch(&mut waker, &mut round).await;
        assert_eq!(report.completed, 1);
        assert_eq!(records.lock().unwrap().len(), 1);
        assert!(waker.backoff.due(&route_key(1)).is_none());
        assert!(waker.coalesce.lock().unwrap().by_target.is_empty());
        assert!(round.next_due().is_none());
    }

    #[test]
    fn route_backoff_evicts_the_earliest_deadline_at_its_bound() {
        let now = Instant::now();
        let mut backoff = RouteBackoffs::default();
        let key = |i: usize| {
            (
                StoreId::from_bytes([1; 16]),
                [1; 32],
                i.to_be_bytes().to_vec(),
            )
        };
        for i in 0..=MAX_ROUTE_BACKOFF {
            let wait = Duration::from_secs(30 + i as u64);
            backoff.record(key(i), DeliveryResult::RetryAfter(wait), now);
        }
        assert_eq!(backoff.by_route.len(), MAX_ROUTE_BACKOFF);
        assert_eq!(backoff.by_deadline.len(), MAX_ROUTE_BACKOFF);
        assert!(backoff.due(&key(0)).is_none());
        assert!(backoff.due(&key(MAX_ROUTE_BACKOFF)).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn unstarted_routes_get_no_backoff_and_the_largest_route_starts_first() {
        let (delivery, records) = SpaceWakeDelivery::delayed(
            (1..=4).map(|endpoint| ([endpoint; 32], Duration::from_secs(5))),
        );
        let (_dir, mut waker) = test_waker(delivery);
        let rows = |live_count: u8| {
            let account = AccountId::from_bytes([5; 32]);
            (1_u8..=8)
                .map(|phone| row(account, phone, vec![wake_store(phone.div_ceil(2), phone)]))
                .chain(
                    (9..9 + live_count)
                        .map(move |phone| row(account, phone, vec![wake_store(9, phone)])),
                )
                .collect()
        };
        let mut large = round(rows(3));
        assert_eq!(large.ready.front().unwrap().key.1, [9; 32]);
        let report = dispatch(&mut waker, &mut large).await;
        assert_eq!(report.completed, 1);
        assert_eq!(report.timed_out, 4);
        assert_eq!(records.lock().unwrap()[0].endpoint, [9; 32]);

        // With one entry, this mailbox queues behind the four dead routes.
        waker.backoff = RouteBackoffs::default();
        let mut small = round(rows(1));
        assert_eq!(small.ready.back().unwrap().key.1, [9; 32]);
        let report = dispatch(&mut waker, &mut small).await;
        assert_eq!(report.completed, 0);
        assert_eq!(report.timed_out, 4);
        assert_eq!(report.unstarted, 1);
        assert!(waker.backoff.due(&route_key(9)).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_future_dated_message_waits_no_longer_than_the_bound_from_its_receipt() {
        let now_ms = 1_000_000;
        let taken = Instant::now();
        let future_dated = (taken, now_ms + 24 * 60 * 60 * 1_000);
        assert!(may_wait(future_dated, Instant::now(), now_ms));
        tokio::time::advance(MAX_MESSAGE_AGE + Duration::from_millis(1)).await;
        let later_ms = now_ms + MAX_MESSAGE_AGE_MS + 1;
        assert!(!may_wait(future_dated, Instant::now(), later_ms));
        assert!(!may_wait((taken, now_ms), Instant::now(), later_ms));
    }
}
