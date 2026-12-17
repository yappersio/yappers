//! One waker's pass (#170): become the Space's active waker when presence
//! says so, take the newly admitted messages whose shared delay elapsed,
//! resolve their typed targets against the stored member registrations, and
//! send one coalesced `SPACE_WAKE` per member mailbox. A lost wake only
//! delays a notice.

use super::{
    mailbox::{DeliveryResult, FrameReply, SpaceWakeDelivery, WakeEntry},
    registrations::RoomRegistrationIndex,
};
use crate::{
    push_registration::PushNetwork, scoped_room::SpaceWakeTargetClass,
    sibling_wake::SIBLING_WAKE_DELAY,
};
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    mailbox::{ids::StoreId, requests::MAX_SPACE_WAKE_TARGETS},
    space_wake::SpaceWakeMailboxRoute,
};
use hub_store::SpaceWakeWakerRegistration;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};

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
type RouteKey = (StoreId, [u8; 32], Vec<u8>);
type WakeDevice = (AccountId, DeviceId);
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
    queued: HashSet<Message>,
    /// A separate quiet period for each phone and wake class.
    coalesce: Cooldowns,
    /// Each room's registration index, loaded once and dropped on a
    /// registration change.
    rooms: BTreeMap<RoomId, RoomRegistrationIndex>,
    /// Routes that failed or asked for quiet, with when they may try again.
    backoff: RouteBackoffs,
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
            queued: HashSet::new(),
            coalesce: Cooldowns::default(),
            rooms: BTreeMap::new(),
            backoff: RouteBackoffs::default(),
        }
    }

    /// One bounded pass at `now_ms`.
    pub(crate) async fn pass(&mut self, now_ms: u64) {
        let app = &self.app;
        let device = &self.device;
        let now = Instant::now();
        self.coalesce
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .prune(now);
        let Some((_, local_account)) = app.scoped_rooms().space_wake_local() else {
            app.sibling_wake.set_space_wake_wanted(false);
            return;
        };
        for room_id in app.sibling_wake.take_space_wake_registration_rooms() {
            self.rooms.remove(&room_id);
        }
        for change in app.sibling_wake.take_space_wake_registration_changes() {
            let room_id = change.room();
            let Some(index) = self.rooms.get_mut(&room_id) else {
                // The store already holds this row; a later load reads it.
                continue;
            };
            match change {
                crate::sibling_wake::SpaceWakeRegistrationChange::Set(row) => {
                    index.set(*row, |account| {
                        app.scoped_rooms()
                            .space_wake_account_roles(room_id, account)
                    });
                }
                crate::sibling_wake::SpaceWakeRegistrationChange::Clear {
                    account, device, ..
                } => {
                    index.clear(account, device, |account| {
                        app.scoped_rooms()
                            .space_wake_account_roles(room_id, account)
                    });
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
            if !app
                .scoped_rooms()
                .space_wake_membership(*room_id, local_account)
            {
                let _ = store.clear_space_wake_registrations(*room_id);
                self.rooms.remove(room_id);
                continue;
            }
            if !app
                .scoped_rooms()
                .space_wake_active_waker(*room_id, device.device_id(), now_ms)
            {
                // Another waker is first: store registrations, stay ready.
                continue;
            }
            active_rooms.insert(*room_id);
        }
        app.sibling_wake
            .set_space_wake_wanted(!active_rooms.is_empty());

        for (message, (taken, created_at_ms)) in app.sibling_wake.take_space_admitted() {
            if self.queued.insert(message) {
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
                self.pending.insert((due, message), pending);
            } else {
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
        (room_id, channel_id, operation): Message,
        now_ms: u64,
        now: Instant,
        expires: Instant,
        pending: &mut Option<WakeRound>,
    ) -> Option<Instant> {
        let app = Arc::clone(&self.app);
        let scoped = app.scoped_rooms();
        let mut facts = scoped
            .space_wake_message_facts(&self.device, room_id, channel_id, operation)
            .ok()??;
        if facts.deleted || facts.held_for_review || facts.newcomer {
            return None;
        }
        if facts.poll_pending {
            return Some(now + PASS_INTERVAL);
        }

        let resumed = pending.is_some();
        if !resumed {
            let index = room_index(&app, &mut self.rooms, room_id, now_ms)?;
            let targets = scoped.space_wake_targets(room_id, channel_id, &facts, index, now_ms);
            let coalesce = self.coalesce.lock().unwrap_or_else(PoisonError::into_inner);
            *pending = Some(group_routes(
                index,
                targets
                    .into_iter()
                    .map(|target| (target.account, target.class, target.devices)),
                |target| !coalesce.blocks(room_id, target, now),
            ));
        }
        let round = pending.as_mut()?;
        let mentioned: HashSet<_> = std::mem::take(&mut facts.member_refs).into_iter().collect();
        let validate = move |route: &SpaceWakeMailboxRoute,
                             entries: &mut Vec<(WakeEntry, WakeTarget)>| {
            if !resumed {
                return;
            }
            // Recheck only the devices in the next frame. A registration
            // refresh, mute, membership change, edit or reconnect can happen
            // while this message is waiting for a mailbox.
            let mut rows = HashMap::new();
            for &(_, target) in entries.iter() {
                let (account, device) = target.device;
                rows.entry(target.device).or_insert_with(|| {
                    app.store()
                        .space_wake_registration(room_id, account, device)
                        .ok()
                        .flatten()
                        .map(|registration| SpaceWakeWakerRegistration {
                            room: room_id,
                            account,
                            device,
                            registration,
                        })
                });
            }
            entries.retain(|&(entry, target)| {
                rows.get(&target.device)
                    .and_then(Option::as_ref)
                    .is_some_and(|row| {
                        row.registration.stores.as_slice().iter().any(|store| {
                            store.mailbox == *route && (store.grant_id, store.slot) == entry
                        })
                    })
            });
            let mut facts = facts.clone();
            let mut accounts: HashSet<_> = rows.keys().map(|(account, _)| *account).collect();
            facts.reply_author = facts
                .reply_author
                .filter(|author| accounts.contains(author));
            accounts.retain(|account| mentioned.contains(account));
            facts.member_refs.extend(accounts);
            let scoped = app.scoped_rooms();
            let index = scoped
                .space_wake_registration_index(room_id, rows.into_values().flatten().collect());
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
            entries.retain(|&(_, target)| eligible.get(&target.device) == Some(&target.class));
        };
        self.deliver_round(room_id, round, expires, validate).await;
        round.next_due()
    }

    async fn deliver_round(
        &mut self,
        room: RoomId,
        round: &mut WakeRound,
        expires: Instant,
        validate: impl Fn(&SpaceWakeMailboxRoute, &mut Vec<(WakeEntry, WakeTarget)>)
        + Send
        + Sync
        + 'static,
    ) -> Dispatch {
        let deadline = expires.min(Instant::now() + MENTION_DEADLINE);
        let scope = Arc::new(RoundDispatch {
            room,
            coalesce: Arc::clone(&self.coalesce),
            covered: Arc::clone(&round.covered),
            validate,
        });
        let mut tasks = JoinSet::new();
        let mut report = Dispatch::default();
        loop {
            while tasks.len() < DELIVERY_CONCURRENCY && Instant::now() < deadline {
                let Some(route) = round.next_route(&self.backoff, Instant::now()) else {
                    break;
                };
                let delivery = self.delivery.clone();
                let scope = Arc::clone(&scope);
                tasks.spawn(async move { send_route(route, delivery, scope, deadline).await });
                report.started += 1;
            }
            let Some(joined) = tasks.join_next().await else {
                break;
            };
            let Ok((route, result)) = joined else {
                continue;
            };
            match result {
                DeliveryResult::Completed => report.completed += 1,
                DeliveryResult::TimedOut => report.timed_out += 1,
                DeliveryResult::Failed | DeliveryResult::RetryAfter(_) => report.failed += 1,
            }
            if let Some(until) = self
                .backoff
                .record(route.key.clone(), result, Instant::now())
            {
                tracing::debug!(?room, store = ?route.key.0, "a Space wake route asked for a retry");
                round.defer(until, route);
            }
        }
        report.unstarted = round.ready.len();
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

#[derive(Clone, Copy)]
struct WakeTarget {
    device: WakeDevice,
    class: SpaceWakeTargetClass,
}

struct RoutedEntry {
    entry: WakeEntry,
    targets: Vec<WakeTarget>,
}

struct DeliveryRoute {
    key: RouteKey,
    mailbox: SpaceWakeMailboxRoute,
    entries: Vec<RoutedEntry>,
    next: usize,
}

struct RouteGroup {
    route: DeliveryRoute,
    by_entry: HashMap<WakeEntry, usize>,
}

/// Each route has its own frame cursor. The ready queue is consumed from the
/// front and the deferred queue is ordered by the next eligible attempt.
#[derive(Default)]
struct WakeRound {
    ready: VecDeque<DeliveryRoute>,
    deferred: BTreeMap<(Instant, RouteKey), DeliveryRoute>,
    covered: Arc<Mutex<HashSet<WakeDevice>>>,
    #[cfg(test)]
    group_visits: usize,
}

impl WakeRound {
    fn next_due(&self) -> Option<Instant> {
        if self.ready.is_empty() {
            self.deferred.first_key_value().map(|((due, _), _)| *due)
        } else {
            Some(Instant::now())
        }
    }

    fn defer(&mut self, due: Instant, route: DeliveryRoute) {
        self.deferred.insert((due, route.key.clone()), route);
    }

    fn next_route(&mut self, backoff: &RouteBackoffs, now: Instant) -> Option<DeliveryRoute> {
        loop {
            let route = if let Some(route) = self.ready.pop_front() {
                route
            } else if self
                .deferred
                .first_key_value()
                .is_some_and(|((due, _), _)| *due <= now)
            {
                self.deferred.pop_first()?.1
            } else {
                return None;
            };
            if let Some(due) = backoff.due(&route.key).filter(|due| *due > now) {
                self.defer(due, route);
            } else {
                return Some(route);
            }
        }
    }
}

fn group_routes(
    index: &RoomRegistrationIndex,
    targets: impl IntoIterator<Item = (AccountId, SpaceWakeTargetClass, BTreeSet<DeviceId>)>,
    eligible: impl Fn(WakeTarget) -> bool,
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
                let key = (
                    mailbox.store,
                    mailbox.endpoint,
                    mailbox.relay_hint.as_slice().to_vec(),
                );
                let route_index = *by_key.entry(key.clone()).or_insert_with(|| {
                    let index = routes.len();
                    routes.push(RouteGroup {
                        route: DeliveryRoute {
                            key,
                            mailbox: mailbox.clone(),
                            entries: Vec::new(),
                            next: 0,
                        },
                        by_entry: HashMap::new(),
                    });
                    index
                });
                let Some(group) = routes.get_mut(route_index) else {
                    continue;
                };
                let entry = (store.grant_id, store.slot);
                let position = *group.by_entry.entry(entry).or_insert_with(|| {
                    let position = group.route.entries.len();
                    group.route.entries.push(RoutedEntry {
                        entry,
                        targets: Vec::new(),
                    });
                    largest = largest.max(group.route.entries.len());
                    position
                });
                if let Some(routed) = group.route.entries.get_mut(position) {
                    routed.targets.push(target);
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

struct RoundDispatch<F> {
    room: RoomId,
    coalesce: Cooldowns,
    covered: Arc<Mutex<HashSet<WakeDevice>>>,
    validate: F,
}

async fn send_route(
    mut route: DeliveryRoute,
    delivery: SpaceWakeDelivery,
    scope: Arc<RoundDispatch<impl Fn(&SpaceWakeMailboxRoute, &mut Vec<(WakeEntry, WakeTarget)>)>>,
    deadline: Instant,
) -> (DeliveryRoute, DeliveryResult) {
    let mut submitted: Vec<(WakeEntry, WakeTarget)> = Vec::new();
    let mut end = route.next;
    let result = delivery
        .deliver(&route.mailbox, deadline, |reply| {
            let now = Instant::now();
            if let Some(reply) = reply {
                route.next = end;
                if reply == FrameReply::Accepted {
                    let mut covered = scope.covered.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut coalesce = scope
                        .coalesce
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    for (_, target) in submitted.drain(..) {
                        if covered.insert(target.device) {
                            coalesce.accept(scope.room, target, now);
                        }
                    }
                }
            }

            while route.next < route.entries.len() && Instant::now() < deadline {
                end = (route.next + MAX_SPACE_WAKE_TARGETS).min(route.entries.len());
                let Some(entries) = route.entries.get(route.next..end) else {
                    break;
                };
                submitted.clear();
                {
                    let covered = scope.covered.lock().unwrap_or_else(PoisonError::into_inner);
                    let coalesce = scope
                        .coalesce
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    for routed in entries {
                        submitted.extend(
                            routed
                                .targets
                                .iter()
                                .copied()
                                .filter(|target| {
                                    !covered.contains(&target.device)
                                        && !coalesce.blocks(scope.room, *target, now)
                                })
                                .map(|target| (routed.entry, target)),
                        );
                    }
                }
                if !submitted.is_empty() {
                    (scope.validate)(&route.mailbox, &mut submitted);
                }
                if !submitted.is_empty() {
                    let distinct: HashSet<_> = submitted.iter().map(|&(entry, _)| entry).collect();
                    let mut frame: Vec<_> = distinct.into_iter().collect();
                    // Each request requires ascending, distinct grant/slot pairs.
                    // The number of different pairs is bounded by the frame size.
                    frame.sort_unstable();
                    return Some(frame);
                }
                route.next = end;
            }
            None
        })
        .await;
    // The frame supplier can itself reach the deadline while filtering work.
    let result = if result == DeliveryResult::Completed && route.next < route.entries.len() {
        DeliveryResult::TimedOut
    } else {
        result
    };
    (route, result)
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
        let previous = self.remove(&key);
        let retry_after = match result {
            DeliveryResult::Completed => return None,
            DeliveryResult::Failed | DeliveryResult::TimedOut => None,
            DeliveryResult::RetryAfter(wait) => Some(wait),
        };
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

/// One room's index, loaded once from the store and kept until a
/// registration or governance change drops it. Expired rows and rows of
/// members the waker no longer sees are skipped and cleared here, never on a
/// per-message walk.
fn room_index<'a>(
    app: &std::sync::Arc<crate::HubApp>,
    rooms: &'a mut BTreeMap<RoomId, RoomRegistrationIndex>,
    room_id: RoomId,
    now_ms: u64,
) -> Option<&'a RoomRegistrationIndex> {
    // A role or member change since the index was built invalidates it even
    // between two passes: a role assigned after it must receive its mention.
    for room in app.sibling_wake.take_space_wake_registration_rooms() {
        rooms.remove(&room);
    }
    if let std::collections::btree_map::Entry::Vacant(entry) = rooms.entry(room_id) {
        let rows = app.store().space_wake_registrations(room_id).ok()?;
        let mut live = Vec::with_capacity(rows.len());
        for row in rows {
            if row.registration.not_after_ms <= now_ms
                || !app
                    .scoped_rooms()
                    .space_wake_membership(room_id, row.account)
            {
                let _ = app.store().clear_space_wake_registration(
                    room_id,
                    row.account,
                    row.device,
                    row.registration.revision.saturating_add(1),
                );
                continue;
            }
            live.push(row);
        }
        let index = app
            .scoped_rooms()
            .space_wake_registration_index(room_id, live);
        entry.insert(index);
    }
    rooms.get(&room_id)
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
        mailbox::ids::{GrantId, SlotId},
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
                    targets: vec![WakeTarget {
                        device: (account, DeviceId::from_bytes([tag; 32])),
                        class: SpaceWakeTargetClass::Mention,
                    }],
                })
                .collect(),
            next: 0,
        }
    }

    async fn dispatch(waker: &mut SpaceWaker, round: &mut WakeRound) -> Dispatch {
        waker
            .deliver_round(room(), round, Instant::now() + MAX_MESSAGE_AGE, |_, _| {})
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
            let room = owner_rooms
                .create_space(&waker.device, "TEST P3 Space", 1_000)
                .unwrap()
                .room_id;
            let channel = owner_rooms
                .create_channel(&waker.device, room, "general", 1_010)
                .unwrap();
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
                .invite(&waker.device, room, account, 1_020)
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
                .request_join(&member.device, &ticket, 1_030)
                .unwrap();
            let acceptance = member_rooms
                .accept_join(&member.device, &ticket, request, 1_040)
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
                    1_050,
                )
                .unwrap();
            owner_rooms
                .ensure_writer_lane(&waker.device, room, channel, 1_060)
                .unwrap();
            Self {
                scopes: (room, channel),
                member: account,
            }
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
                .author_text(
                    &waker.device,
                    room,
                    channel,
                    "TEST P3 post",
                    &[],
                    None,
                    None,
                    at,
                    None,
                    None,
                )
                .unwrap()
                .operation_id;
            (room, channel, operation)
        }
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
            route.entries.push(RoutedEntry {
                entry: (GrantId::from_bytes(bytes), SlotId::from_bytes(bytes)),
                targets: vec![WakeTarget {
                    device: (account, DeviceId::from_bytes(phone)),
                    class: SpaceWakeTargetClass::Mention,
                }],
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
        assert_eq!(round.covered.lock().unwrap().len(), MAX_SPACE_WAKE_TARGETS);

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
