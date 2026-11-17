//! One waker's pass (#170): become the Space's active waker when presence
//! says so, take the newly admitted messages whose shared delay elapsed,
//! resolve their typed targets against the stored member registrations, and
//! send one coalesced `SPACE_WAKE` per member mailbox. A lost wake only
//! delays a notice.

use super::mailbox::SpaceWakeDelivery;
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
use tokio::time::Instant;

/// The most a mention may wake one member in one Space.
const MENTION_COALESCE: Duration = Duration::from_secs(30);
/// The most ALL-level activity may wake one member in one Space.
const ALL_COALESCE: Duration = Duration::from_secs(5 * 60);
/// A message older than this never wakes anyone; the phone syncs it anyway.
const MAX_MESSAGE_AGE_MS: u64 = 10 * 60 * 1_000;
/// How often a pass runs without a notification; short enough to take over
/// from a lapsed waker, long enough to stay quiet.
const PASS_INTERVAL: Duration = Duration::from_secs(5);

type Message = (RoomId, RoomChannelId, RoomOperationId);
type RouteKey = (StoreId, [u8; 32], Vec<u8>);
type RouteEntries = (SpaceWakeMailboxRoute, BTreeSet<(GrantId, SlotId)>);
type WakesByRoute = BTreeMap<RouteKey, RouteEntries>;

#[derive(Clone, Copy, Debug, Default)]
struct Coalesce {
    mention_until: Option<Instant>,
    all_until: Option<Instant>,
}

/// One waker's in-memory pass state.
pub(crate) struct SpaceWaker {
    app: std::sync::Arc<crate::HubApp>,
    device: std::sync::Arc<hub_crypto::DeviceKeyBundle>,
    delivery: SpaceWakeDelivery,
    /// Messages waiting for their shared sibling-wake delay.
    pending: BTreeMap<Message, (Instant, u64, u64)>,
    /// Per member and Space, when a mention or ALL wake may next go.
    coalesce: BTreeMap<(RoomId, AccountId), Coalesce>,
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
        let Some((_local_device, local_account)) = app.scoped_rooms().space_wake_local() else {
            app.sibling_wake.set_space_wake_wanted(false);
            return;
        };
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
                self.wake_message(message, value.2, now_ms, now).await;
            } else if now_ms.saturating_sub(value.2) <= MAX_MESSAGE_AGE_MS {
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
        let registrations = app
            .store()
            .space_wake_registrations(room_id)
            .unwrap_or_default();
        let mut live = Vec::with_capacity(registrations.len());
        for row in registrations {
            if app
                .scoped_rooms()
                .space_wake_membership(room_id, row.account)
            {
                live.push(row);
            } else if app
                .store()
                .clear_space_wake_registration(
                    room_id,
                    row.account,
                    row.device,
                    row.registration.revision.saturating_add(1),
                )
                .is_err()
            {
                tracing::debug!(?room_id, "a removed member's wake row stayed");
            }
        }
        let online = app
            .scoped_rooms()
            .space_wake_online_accounts(room_id, now_ms);
        let targets = app
            .scoped_rooms()
            .space_wake_targets(room_id, channel_id, &facts, &live, &online);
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
            let mut targeted = false;
            for row in live.iter().filter(|row| row.account == account) {
                add_registration(&mut by_route, row);
                targeted = true;
            }
            if !targeted {
                continue;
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
        for (_, (route, entries)) in by_route {
            let entries: Vec<_> = entries.into_iter().collect();
            let delivered = self.delivery.deliver(&route, &entries).await;
            if delivered == 0 {
                tracing::debug!(
                    ?room_id,
                    store = ?route.store,
                    "a Space wake did not reach its mailbox"
                );
            }
        }
    }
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
