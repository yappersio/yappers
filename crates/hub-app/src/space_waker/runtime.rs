//! One waker's pass (#170): become the Space's active waker when presence
//! says so, take the newly admitted messages whose shared delay elapsed,
//! resolve their typed targets against the stored member registrations, and
//! send one coalesced `SPACE_WAKE` per member mailbox. A lost wake only
//! delays a notice.

use super::{
    mailbox::{DeliveryResult, SpaceWakeDelivery},
    registrations::RoomRegistrationIndex,
};
use crate::{
    push_registration::PushNetwork, scoped_room::SpaceWakeTargetClass,
    sibling_wake::SIBLING_WAKE_DELAY,
};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    mailbox::ids::{GrantId, SlotId, StoreId},
    space_wake::SpaceWakeMailboxRoute,
};
use hub_store::SpaceWakeWakerRegistration;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};

/// The most a mention may wake one member in one Space.
const MENTION_COALESCE: Duration = Duration::from_secs(30);
/// The most ALL-level activity may wake one member in one Space.
const ALL_COALESCE: Duration = Duration::from_secs(5 * 60);
/// A message older than this never wakes anyone; the phone syncs it anyway.
const MAX_MESSAGE_AGE_MS: u64 = 10 * 60 * 1_000;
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

type Message = (RoomId, RoomChannelId, RoomOperationId);
type RouteKey = (StoreId, [u8; 32], Vec<u8>);
type RouteEntries = (SpaceWakeMailboxRoute, BTreeSet<(GrantId, SlotId)>);
type WakesByRoute = BTreeMap<RouteKey, RouteEntries>;
type DeliveryRoute = (RouteKey, SpaceWakeMailboxRoute, Vec<(GrantId, SlotId)>);

#[derive(Clone, Copy, Debug, Default)]
struct Coalesce {
    mention_until: Option<Instant>,
    all_until: Option<Instant>,
}

/// How long one failing route stays out of the next mentions.
#[derive(Clone, Copy, Debug)]
struct RouteBackoff {
    until: Instant,
    failures: u32,
}

/// One waker's in-memory pass state.
pub(crate) struct SpaceWaker {
    app: std::sync::Arc<crate::HubApp>,
    device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
    delivery: SpaceWakeDelivery,
    /// Messages waiting for their shared sibling-wake delay.
    pending: BTreeMap<Message, (Instant, u64)>,
    /// Per member and Space, when a mention or ALL wake may next go.
    coalesce: BTreeMap<(RoomId, AccountId), Coalesce>,
    /// Each room's registration index, loaded once and dropped on a
    /// registration change.
    rooms: BTreeMap<RoomId, RoomRegistrationIndex>,
    /// Routes that failed or asked for quiet, with when they may try again.
    backoff: BTreeMap<RouteKey, RouteBackoff>,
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
            coalesce: BTreeMap::new(),
            rooms: BTreeMap::new(),
            backoff: BTreeMap::new(),
        }
    }

    /// One bounded pass at `now_ms`.
    pub(crate) async fn pass(&mut self, now_ms: u64) {
        let app = &self.app;
        let device = &self.device;
        let now = Instant::now();
        self.coalesce.retain(|_, held| {
            held.mention_until.is_some_and(|at| at > now)
                || held.all_until.is_some_and(|at| at > now)
        });
        let Some((_, local_account)) = app.scoped_rooms().space_wake_local() else {
            app.sibling_wake.set_space_wake_wanted(false);
            return;
        };
        for room_id in app.sibling_wake.take_space_wake_registration_rooms() {
            self.rooms.remove(&room_id);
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

        for (message, value) in app.sibling_wake.take_space_admitted() {
            self.pending.entry(message).or_insert(value);
        }
        let pending = std::mem::take(&mut self.pending);
        for (message, value) in pending {
            if active_rooms.contains(&message.0) && value.0 + SIBLING_WAKE_DELAY <= now {
                self.wake_message(message, value.1, now_ms, now).await;
            } else if now_ms.saturating_sub(value.1) <= MAX_MESSAGE_AGE_MS {
                self.pending.insert(message, value);
            }
        }
    }

    pub(crate) async fn wake_message(
        &mut self,
        (room_id, channel_id, operation): Message,
        created_at_ms: u64,
        now_ms: u64,
        now: Instant,
    ) {
        if now_ms.saturating_sub(created_at_ms) > MAX_MESSAGE_AGE_MS {
            return;
        }
        let app = &self.app;
        let facts = match app.scoped_rooms().space_wake_message_facts(
            &self.device,
            room_id,
            channel_id,
            operation,
        ) {
            Ok(Some(facts)) => facts,
            Ok(None) | Err(_) => return,
        };
        if facts.deleted || facts.held_for_review || facts.newcomer {
            return;
        }
        let Some(index) = room_index(&self.app, &mut self.rooms, room_id, now_ms) else {
            return;
        };
        let online = app
            .scoped_rooms()
            .space_wake_online_accounts(room_id, now_ms);
        let targets = app
            .scoped_rooms()
            .space_wake_targets(room_id, channel_id, &facts, index, &online, now_ms);
        if targets.is_empty() {
            return;
        }
        let mut by_route = WakesByRoute::new();
        let mut woke = false;
        for (account, class) in targets {
            let coalesce = self.coalesce.entry((room_id, account)).or_default();
            let blocked = match class {
                SpaceWakeTargetClass::Mention => coalesce.mention_until.is_some_and(|at| now < at),
                SpaceWakeTargetClass::All => coalesce.all_until.is_some_and(|at| now < at),
            };
            if blocked {
                continue;
            }
            let rows = index.rows_for(account);
            if rows.is_empty() {
                continue;
            }
            for row in rows {
                add_registration(&mut by_route, row);
            }
            match class {
                SpaceWakeTargetClass::Mention => {
                    coalesce.mention_until = Some(now + MENTION_COALESCE);
                }
                SpaceWakeTargetClass::All => {
                    coalesce.all_until = Some(now + ALL_COALESCE);
                }
            }
            woke = true;
        }
        if !woke {
            return;
        }
        let now_instant = Instant::now();
        let mut due = Vec::new();
        for (key, (route, entries)) in by_route {
            if self
                .backoff
                .get(&key)
                .is_some_and(|held| held.until > now_instant)
            {
                continue;
            }
            due.push((key, route, entries.into_iter().collect::<Vec<_>>()));
        }
        if due.is_empty() {
            return;
        }
        let (results, timed_out) = deliver_concurrently(&self.delivery, due).await;
        for (key, result) in results {
            self.note_delivery(key, result, now_instant, room_id);
        }
        for key in timed_out {
            self.note_delivery(
                key,
                DeliveryResult {
                    failed: true,
                    ..DeliveryResult::default()
                },
                now_instant,
                room_id,
            );
        }
    }

    /// One route's outcome: a success clears its backoff, a failure or a
    /// mailbox asking for quiet delays the next attempt.
    fn note_delivery(
        &mut self,
        key: RouteKey,
        result: DeliveryResult,
        now: Instant,
        room_id: RoomId,
    ) {
        if result.failed || result.delivered == 0 {
            let failures = self
                .backoff
                .get(&key)
                .map_or(1, |held| held.failures.saturating_add(1));
            let wait = route_backoff(failures, result.retry_after);
            self.backoff.insert(
                key.clone(),
                RouteBackoff {
                    until: now + wait,
                    failures,
                },
            );
            tracing::debug!(
                ?room_id,
                store = ?key.0,
                "a Space wake did not reach its mailbox"
            );
        } else {
            self.backoff.remove(&key);
        }
    }
}

/// Delivers every due route with bounded concurrency under one shared
/// deadline. Returns the completed results and the routes the deadline cut
/// short, so none is silently treated as delivered.
async fn deliver_concurrently(
    delivery: &SpaceWakeDelivery,
    routes: Vec<DeliveryRoute>,
) -> (Vec<(RouteKey, DeliveryResult)>, Vec<RouteKey>) {
    let deadline = Instant::now() + MENTION_DEADLINE;
    let mut remaining = std::collections::VecDeque::from(routes);
    let mut in_flight: BTreeSet<RouteKey> =
        remaining.iter().map(|(key, _, _)| key.clone()).collect();
    let mut results = Vec::new();
    let mut set = JoinSet::new();
    loop {
        while set.len() < DELIVERY_CONCURRENCY {
            let Some((key, route, entries)) = remaining.pop_front() else {
                break;
            };
            let delivery = delivery.clone();
            set.spawn(async move { (key, delivery.deliver(&route, &entries).await) });
        }
        if set.is_empty() {
            break;
        }
        match tokio::time::timeout_at(deadline, set.join_next()).await {
            Ok(Some(Ok((key, result)))) => {
                in_flight.remove(&key);
                results.push((key, result));
            }
            Ok(Some(Err(_))) => {}
            Ok(None) => break,
            Err(_) => {
                set.abort_all();
                break;
            }
        }
    }
    (results, in_flight.into_iter().collect())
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

fn add_registration(by_route: &mut WakesByRoute, row: &SpaceWakeWakerRegistration) {
    for store in row.registration.stores.as_slice() {
        let route = &store.mailbox;
        let key = (
            route.store,
            route.endpoint,
            route.relay_hint.as_slice().to_vec(),
        );
        by_route
            .entry(key)
            .or_insert_with(|| (route.clone(), BTreeSet::new()))
            .1
            .insert((store.grant_id, store.slot));
    }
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

    #[test]
    fn one_member_with_two_phones_gets_both_slots_in_one_frame() {
        use hub_core::{
            bounded::{BoundedBytes, BoundedVec},
            ids::DeviceId,
            space_wake::{
                SpaceWakeChannel, SpaceWakeLevel, SpaceWakeMailboxRoute, SpaceWakeRegistration,
                SpaceWakeStore,
            },
            wire::WireVersion,
        };
        let route = SpaceWakeMailboxRoute {
            store: StoreId::from_bytes([1; 16]),
            endpoint: [2; 32],
            relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
        };
        let row = |slot: u8| SpaceWakeWakerRegistration {
            room: RoomId::from_bytes([3; 32]),
            account: AccountId::from_bytes([4; 32]),
            device: DeviceId::from_bytes([slot; 32]),
            registration: SpaceWakeRegistration {
                version: WireVersion::new(),
                room: RoomId::from_bytes([3; 32]),
                stores: BoundedVec::new(vec![SpaceWakeStore {
                    mailbox: route.clone(),
                    grant_id: GrantId::from_bytes([slot; 16]),
                    slot: SlotId::from_bytes([slot; 16]),
                }])
                .unwrap(),
                level: SpaceWakeLevel::MENTIONS,
                channels: BoundedVec::<SpaceWakeChannel, 64>::new(Vec::new()).unwrap(),
                revision: 1,
                issued_at_ms: 1_800_000_000_000,
                not_after_ms: 1_802_592_000_000,
                ext: Default::default(),
            },
        };
        let mut by_route = BTreeMap::new();
        add_registration(&mut by_route, &row(1));
        add_registration(&mut by_route, &row(2));
        let (_, entries) = by_route.values().next().unwrap();
        assert_eq!(entries.len(), 2);
    }

    /// Item 5: two dead member routes sleep while a live route is delivered;
    /// the live one is not queued behind them.
    #[tokio::test]
    async fn two_dead_routes_do_not_delay_a_live_one() {
        use hub_core::bounded::BoundedBytes;
        let (delivery, records) = SpaceWakeDelivery::delayed([
            ([1; 32], Duration::from_secs(5)),
            ([2; 32], Duration::from_secs(5)),
        ]);
        let route = |endpoint: [u8; 32]| SpaceWakeMailboxRoute {
            store: StoreId::from_bytes([9; 16]),
            endpoint,
            relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
        };
        let entry = (GrantId::from_bytes([1; 16]), SlotId::from_bytes([2; 16]));
        let routes = [[1; 32], [2; 32], [3; 32]]
            .into_iter()
            .map(|endpoint| {
                let route = route(endpoint);
                (
                    (route.store, route.endpoint, Vec::new()),
                    route,
                    vec![entry],
                )
            })
            .collect();
        let began = std::time::Instant::now();
        let (results, timed_out) = deliver_concurrently(&delivery, routes).await;
        assert!(began.elapsed() < Duration::from_secs(2));
        let records = records.lock().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].endpoint, [3; 32]);
        assert_eq!(results.len(), 1);
        assert_eq!(timed_out.len(), 2);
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
        let mut held = Coalesce::default();
        assert!(held.mention_until.is_none());
        held.mention_until = Some(now + MENTION_COALESCE);
        assert!(held.mention_until.is_some_and(|at| now < at));
        assert!(held.all_until.is_none());
        held.all_until = Some(now + ALL_COALESCE);
        assert!(held.all_until.is_some_and(|at| now < at));
    }
}
