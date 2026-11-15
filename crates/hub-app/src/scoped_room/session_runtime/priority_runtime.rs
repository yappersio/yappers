//! Native session budgeting with peer-proven whole-opening completion.
//! Old peers retain an explicitly reported per-Space compatibility fallback.
use super::super::session_budget::{
    BudgetContext, BudgetPlan, NotificationPriority, RoomPriorityInput, SessionPriorityBook,
};
use super::*;
use crate::scoped_session_priorities::EffectiveSessionNotificationLevel;
use hub_core::ids::RoomChannelId;

mod maintenance;
use maintenance::MaintenanceRounds;

const PRIORITY_ROOM_CAP: usize = 4096;
const PENDING_NOTICE_LIFETIME: Duration = Duration::from_secs(30);
/// The longest visit floor: a room not on `All` notifications.
const MAX_VISIT_PERIOD: Duration = Duration::from_secs(60);
/// How often consecutive early rounds double their wait: at most sixteen
/// floors between two of them while a room never goes idle.
const EARLY_ROUND_DOUBLINGS: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionBudgetFallback {
    None,
    #[cfg(any(test, feature = "scale-lab"))]
    CatalogUnavailable,
    #[cfg(any(test, feature = "scale-lab"))]
    CatalogCapacity,
    #[cfg(any(test, feature = "scale-lab"))]
    ProtectedCoverRotating,
    #[cfg(any(test, feature = "scale-lab"))]
    CatalogPending,
    #[cfg(any(test, feature = "scale-lab"))]
    TransientAdmission,
    #[cfg(any(test, feature = "scale-lab"))]
    ActiveServiceOverflow,
    HeadlessCompatibility,
    BudgetComputationFailed,
}
impl SessionBudgetFallback {
    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::CatalogUnavailable => "catalog_unavailable",
            Self::CatalogCapacity => "catalog_capacity",
            Self::ProtectedCoverRotating => "protected_cover_rotating",
            Self::CatalogPending => "catalog_pending",
            Self::TransientAdmission => "transient_admission",
            Self::ActiveServiceOverflow => "active_service_overflow",
            Self::HeadlessCompatibility => "headless_compatibility",
            Self::BudgetComputationFailed => "budget_computation_failed",
        }
    }
}
#[cfg(any(test, feature = "scale-lab"))]
#[derive(Clone, Debug)]
pub(crate) struct SessionBudgetSnapshot {
    pub budget_enforced: bool,
    pub unread_signal_available: bool,
    pub fallback: SessionBudgetFallback,
    pub requested_off_screen_limit: usize,
    pub off_screen_live: usize,
    pub on_screen_live: usize,
    pub observed_peak_off_screen: usize,
    pub in_flight: usize,
    pub indexed_rooms: usize,
    pub planned_persistent_rooms: usize,
    pub planned_persistent_slots: usize,
    pub room_priority: Option<RoomPriorityInput>,
    pub uncatalogued_rooms: usize,
    pub catalog_pending_sessions: usize,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub catalog_capacity_sessions: usize,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub visits_live: usize,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub failed_visits: u64,
    pub completed_visits: u64,
    #[cfg_attr(test, allow(dead_code))] // Read only by the scale-lab probe.
    pub room_last_completed_visit_at: Option<Instant>,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub protected_rotating: bool,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub overdue_visits: usize,
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab diagnostic consumer.
    pub oldest_visit_overdue_ms: u64,
    /// Rooms whose admitted activity no completed round has covered yet.
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab probe.
    pub maintenance_dirty_rooms: usize,
    /// Rooms with a maintenance round prepared and not yet ended.
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab probe.
    pub maintenance_rounds: usize,
    /// Rooms waiting out a failed visit's retry backoff.
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab probe.
    pub visit_retries_pending: usize,
    /// Maintenance rounds that ended without one dial.
    #[cfg_attr(test, allow(dead_code))] // Read by the scale-lab probe.
    pub empty_maintenance_rounds: u64,
}
#[derive(Default)]
struct RoomSignals {
    activity: Option<Instant>,
    activity_revision: u64,
    pending_until: Option<Instant>,
    pending_channel: Option<RoomChannelId>,
    mirrored: bool,
    last_notice: Option<RoomOperationId>,
}
#[derive(Default)]
pub(super) struct PriorityRuntime {
    book: SessionPriorityBook,
    signals: BTreeMap<RoomId, RoomSignals>,
    inputs: BTreeMap<RoomId, RoomPriorityInput>,
    pending_deadlines: BTreeSet<(Instant, RoomId)>,
    live_counts: BTreeMap<RoomId, usize>,
    live_total: usize,
    peak: usize,
    failed: bool,
    full_target: usize,
    requested: Option<BudgetPlan>,
    cached_fallback: Option<SessionBudgetFallback>,
    requested_order: Vec<RoomId>,
    requested_slots: usize,
    budget_slots: BTreeSet<SessionSlot>,
    uncatalogued_rooms: BTreeSet<RoomId>,
    last_visit: BTreeMap<RoomId, Instant>,
    visit_started_at: BTreeMap<RoomId, Instant>,
    visit_retry_until: BTreeMap<RoomId, Instant>,
    visit_cursor: Option<RoomId>,
    protected_rotating: bool,
    effective_limit: usize,
    allocation_changes: BTreeSet<RoomId>,
    pinned_overflow: bool,
    failed_visits: u64,
    completed_visits: u64,
    unread_available: BTreeSet<RoomId>,
    visitable_rooms: BTreeSet<RoomId>,
    first_plan_at: Option<Instant>,
    /// The phone app is suspended: no Space is on screen and the reduced profile applies.
    mobile_background: bool,
    maintenance: MaintenanceRounds,
    maintenance_dirty: BTreeSet<RoomId>,
    covered_activity_revisions: BTreeMap<RoomId, u64>,
    /// Each room's last round its time floor had not yet allowed.
    early_rounds: BTreeMap<RoomId, EarlyRound>,
    /// Rounds that ended without one dial: no candidate was dialable.
    #[cfg(any(test, feature = "scale-lab"))]
    empty_rounds: u64,
}

/// A round only uncovered activity started inside the time floor. The next
/// such round waits one floor after this one began, doubled for each early
/// round since the room last went idle ([`EARLY_ROUND_DOUBLINGS`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EarlyRound {
    at: Instant,
    streak: u32,
}
impl PriorityRuntime {
    pub(super) fn new(full_target: usize) -> Self {
        Self {
            full_target,
            ..Self::default()
        }
    }
    /// Switches the budget profile with the phone's foreground state; the next
    /// [`Self::record_plan`] lays out the new plan.
    pub(super) fn set_mobile_background(&mut self, background: bool) {
        self.mobile_background = background;
    }

    pub(super) const fn is_mobile_background(&self) -> bool {
        self.mobile_background
    }

    /// What the budget sees on screen: nothing while the phone app is suspended.
    pub(super) fn on_screen(&self, app: &HubApp) -> Option<RoomId> {
        if self.mobile_background {
            None
        } else {
            app.scoped_room_runtime.viewing().planning_state().1
        }
    }

    fn budget_context(&self, app: &HubApp) -> BudgetContext {
        let (told, _) = app.scoped_room_runtime.viewing().planning_state();
        BudgetContext {
            told,
            on_screen: self.on_screen(app),
            full_outbound_target: self.full_target,
            background: self.mobile_background,
        }
    }

    pub(super) fn record_plan(&mut self, app: &Arc<HubApp>) {
        let before = self.requested_order.clone();
        let context = self.budget_context(app);
        if context.told {
            self.first_plan_at.get_or_insert_with(Instant::now);
        }
        self.cached_fallback = Some(
            self.computed(context)
                .err()
                .unwrap_or(SessionBudgetFallback::None),
        );
        let next = self.book.plan(context).ok();
        let changed = next != self.requested;
        self.requested = next;
        self.requested_order = self
            .requested
            .as_ref()
            .into_iter()
            .flat_map(|plan| plan.rooms.keys().copied())
            .collect();
        self.requested_order
            .sort_by(|a, b| self.book.compare_priority(*a, *b));
        if changed || before != self.requested_order {
            self.allocation_changes.extend(
                before
                    .into_iter()
                    .chain(self.requested_order.iter().copied()),
            );
        }
        let eligible: BTreeSet<_> = self
            .requested
            .as_ref()
            .into_iter()
            .flat_map(|plan| plan.rooms.iter())
            .filter(|(room, allocation)| {
                Some(**room) != context.on_screen && !allocation.visit_only
            })
            .map(|(room, _)| *room)
            .collect();
        self.maintenance.retain(&eligible);
        self.maintenance_dirty
            .retain(|room| eligible.contains(room));
        self.covered_activity_revisions
            .retain(|room, _| eligible.contains(room));
        // Kept across eligibility changes until it can constrain nothing, so
        // a room that leaves and re-enters the plan cannot renew its credit.
        self.early_rounds.retain(|_, early| {
            early.at.elapsed() < MAX_VISIT_PERIOD * (1 << EARLY_ROUND_DOUBLINGS)
        });
        self.requested_slots = self
            .requested_order
            .iter()
            .filter(|room| Some(**room) != context.on_screen)
            .filter_map(|room| {
                self.requested
                    .as_ref()
                    .and_then(|plan| self.book.allocation_for(*room, plan, context))
            })
            .map(|allocation| allocation.total_persistent_limit)
            .fold(0usize, usize::saturating_add);
    }

    pub(super) fn take_allocation_changes(&mut self) -> BTreeSet<RoomId> {
        std::mem::take(&mut self.allocation_changes)
    }
    pub(super) async fn preempt_for_mentions(
        &mut self,
        sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
        selected: &mut BTreeMap<SessionSlot, SessionEntry>,
        serving: &ServingSessions,
    ) {
        if self
            .requested
            .as_ref()
            .is_none_or(|plan| plan.headless || !plan.allow_visits)
        {
            return;
        }
        let wanted: Vec<_> = self
            .requested_order
            .iter()
            .copied()
            .filter(|room| {
                self.inputs
                    .get(room)
                    .is_some_and(|input| input.pending_mention)
            })
            .take(4)
            .collect();
        for room in wanted {
            let (first, last) = room_session_bounds(room);
            if sessions
                .range(first..=last)
                .chain(selected.range(first..=last))
                .any(|(_, entry)| !entry.handle.is_finished())
            {
                continue;
            }
            let mut victims: Vec<_> = self
                .budget_slots
                .iter()
                .copied()
                .filter(|slot| {
                    slot.0 != room
                        && !session_busy(
                            serving,
                            *slot,
                            sessions.get(slot).or_else(|| selected.get(slot)),
                            Instant::now(),
                        )
                        && self.book.compare_priority(room, slot.0).is_lt()
                })
                .filter(|slot| {
                    sessions
                        .get(slot)
                        .or_else(|| selected.get(slot))
                        .is_some_and(|entry| entry.visit)
                })
                .collect();
            victims.sort_by(|a, b| self.book.compare_priority(b.0, a.0));
            if let Some(slot) = victims.first().copied()
                && let Some(entry) = sessions.remove(&slot).or_else(|| selected.remove(&slot))
            {
                tracing::info!(
                    room = ?slot.0,
                    peer = ?slot.1,
                    outbound = entry.outbound,
                    lasted = ?entry.established.elapsed(),
                    reason = "mention_preempt",
                    "scoped session runtime: ending an off-screen visit for a room with a mention"
                );
                // This is an interrupted attempt, never completed evidence.
                self.note_visit_end(slot_key(&slot), false, Instant::now());
                entry.handle.retire(false, None);
                self.budget_slots.remove(&slot);
            }
        }
    }
    pub(super) fn allocation(
        &self,
        app: &Arc<HubApp>,
        room: RoomId,
    ) -> Option<super::super::session_budget::RoomAllocation> {
        self.requested.as_ref().and_then(|plan| {
            self.book
                .allocation_for(room, plan, self.budget_context(app))
        })
    }
    fn visit_period(&self, room: RoomId) -> Duration {
        if self.mobile_background {
            return MAX_VISIT_PERIOD;
        }
        if self
            .inputs
            .get(&room)
            .is_some_and(|input| input.notification == NotificationPriority::All)
        {
            Duration::from_secs(10)
        } else {
            MAX_VISIT_PERIOD
        }
    }

    pub(super) fn visit_rooms(
        &mut self,
        app: &Arc<HubApp>,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        now: Instant,
    ) -> Vec<RoomId> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = crate::scoped_room::metrics::Timer::start(
            crate::scoped_room::metrics::Phase::SessionReconcile,
        );
        if self
            .requested
            .as_ref()
            .is_none_or(|plan| plan.headless || !plan.allow_visits)
        {
            return Vec::new();
        }
        let start = self.visit_cursor.unwrap_or(RoomId::from_bytes([0; 32]));
        let rooms: Vec<_> = self.book.room_ids_from(start, 8).collect();
        let mut due = Vec::new();
        for room in rooms {
            let mut bytes = *room.as_bytes();
            for byte in bytes.iter_mut().rev() {
                *byte = byte.wrapping_add(1);
                if *byte != 0 {
                    break;
                }
            }
            self.visit_cursor = Some(RoomId::from_bytes(bytes));
            let (first, last) = room_session_bounds(room);
            if self
                .visit_retry_until
                .get(&room)
                .is_some_and(|until| now < *until)
                || !self.visitable_rooms.contains(&room)
                || self.uncatalogued_rooms.contains(&room)
                || self.allocation(app, room).is_none_or(|allocation| {
                    !allocation.visit_only && !self.maintenance_due(room, now)
                })
                || sessions.range(first..=last).any(|(slot, entry)| {
                    !entry.handle.is_finished()
                        && (self
                            .allocation(app, room)
                            .is_some_and(|allocation| allocation.visit_only)
                            || (entry.visit && !self.maintenance.is_active(slot_key(slot))))
                })
                || !self.visit_floor_ready(
                    room,
                    now,
                    self.allocation(app, room)
                        .is_some_and(|allocation| !allocation.visit_only),
                )
            {
                continue;
            }
            due.push(room);
            if due.len() == 2 {
                break;
            }
        }
        due
    }

    pub(super) async fn maintain_budget(
        &mut self,
        app: &Arc<HubApp>,
        sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
        covers: &mut CoverCache,
        serving: &ServingSessions,
    ) -> BTreeSet<RoomId> {
        let Some(plan) = self.requested.as_ref().filter(|plan| !plan.headless) else {
            return BTreeSet::new();
        };
        let base = plan
            .off_screen_limit
            .min(super::super::session_budget::PROTECTED_SESSION_CEILING);
        let protected_reserve = usize::from(self.inputs.len() > plan.rooms.len()) * 2;
        let reserve =
            protected_reserve.max(usize::from(base <= 24 && self.maintenance.needs_reserve()) * 2);
        let on_screen = self.on_screen(app);
        let now = Instant::now();
        let mut keys: Vec<_> = self
            .budget_slots
            .iter()
            .copied()
            .filter(|slot| sessions.contains_key(slot))
            .collect();
        keys.sort_by(|a, b| {
            session_busy(serving, *b, sessions.get(b), now)
                .cmp(&session_busy(serving, *a, sessions.get(a), now))
                .then_with(|| self.book.compare_priority(a.0, b.0))
                .then_with(|| sessions[a].established.cmp(&sessions[b].established))
        });
        let mut connected: BTreeMap<RoomId, BTreeSet<AccountId>> = BTreeMap::new();
        for slot in &keys {
            if let Some(peer) = slot.1.member()
                && !sessions[slot].handle.is_finished()
                && !(sessions[slot].visit && self.maintenance.is_active(slot_key(slot)))
            {
                connected.entry(slot.0).or_default().insert(peer);
            }
        }
        let mut kept = 0;
        let mut room_counts: BTreeMap<RoomId, usize> = BTreeMap::new();
        let mut siblings = BTreeSet::new();
        let mut protected_keys = BTreeSet::new();
        let mut victims = Vec::new();
        let rotate_cover = self.protected_rotating;
        self.protected_rotating = false;
        self.pinned_overflow = false;
        let mut protected_representatives = BTreeSet::new();
        let mut promoted_keys = BTreeSet::new();
        for slot in keys {
            let entry = &sessions[&slot];
            if entry.handle.is_finished() {
                continue;
            }
            if Some(slot.0) != on_screen
                && (entry.handle.opening_status() == sync::OpeningStatus::CapacityFallback
                    || (entry.handle.opening_status() == sync::OpeningStatus::Unknown
                        && now.duration_since(entry.established) >= Duration::from_secs(30)))
            {
                self.uncatalogued_rooms.insert(slot.0);
                self.covered_activity_revisions.remove(&slot.0);
                continue;
            }
            if self.uncatalogued_rooms.contains(&slot.0) || Some(slot.0) == on_screen {
                continue;
            }
            let maintenance = entry.visit && self.maintenance.is_active(slot_key(&slot));
            // SW-18: a session busy with content -- fetched over, or
            // serving its peer a transfer -- is kept past its 30 s.
            let pinned = session_busy(serving, slot, Some(entry), now);
            let private_needed = slot.1.member().is_some_and(|peer| {
                governance::state(app, slot.0)
                    .ok()
                    .and_then(|state| {
                        covers
                            .get(
                                app,
                                slot.0,
                                app.scoped_rooms().local_account_id().ok()?,
                                &state,
                            )
                            .ok()
                    })
                    .is_some_and(|cover| {
                        private_cover_needs_session(
                            &cover,
                            connected.get(&slot.0).unwrap_or(&BTreeSet::new()),
                            peer,
                            entry.visit
                                && !connected
                                    .get(&slot.0)
                                    .is_some_and(|peers| peers.contains(&peer)),
                        )
                    })
            });
            // A device of the local account is not a Space session: the reduced
            // profile keeps every sibling link, outside its budget.
            if self.mobile_background && slot.1.is_sibling() {
                sessions.get_mut(&slot).unwrap().visit = false;
                continue;
            }
            if maintenance && !private_needed {
                // A redundant visitor stays temporary; content service
                // pins still protect its retirement in the visit loop.
                continue;
            }
            let protected = pinned
                || (private_needed
                    && slot
                        .1
                        .member()
                        .is_some_and(|peer| protected_representatives.insert((slot.0, peer))));
            if protected {
                protected_keys.insert(slot);
            }
            let allocation = self.allocation(app, slot.0);
            let count = room_counts.entry(slot.0).or_default();
            let eligible = allocation.is_some_and(|allocation| {
                !allocation.visit_only && *count < allocation.total_persistent_limit
            });
            let sibling_allowed = !slot.1.is_sibling() || siblings.insert(slot.0);
            if pinned
                || (sibling_allowed
                    && ((eligible && kept < base.saturating_sub(reserve))
                        || (protected && kept < 48usize.saturating_sub(protected_reserve))))
            {
                kept += 1;
                *count += 1;
                sessions.get_mut(&slot).unwrap().visit = false;
                if maintenance {
                    // A policy/device loss can change the physical cover without
                    // changing GovernanceState. Promote only after admission;
                    // a deferred reader retains its old visit accounting.
                    self.maintenance.promote(slot_key(&slot));
                    self.covered_activity_revisions.remove(&slot.0);
                    promoted_keys.insert(slot);
                    if let Some(peer) = slot.1.member() {
                        connected.entry(slot.0).or_default().insert(peer);
                    }
                }
                if pinned && kept > 48 {
                    self.pinned_overflow = true;
                }
            } else if !self.mobile_background
                && entry.outbound
                && self
                    .allocation(app, slot.0)
                    .is_some_and(|allocation| allocation.visit_only)
            {
                sessions.get_mut(&slot).unwrap().visit = true;
            } else if self.mobile_background
                || now.duration_since(entry.established) >= Duration::from_secs(30)
            {
                victims.push(slot);
                if protected {
                    self.protected_rotating = true;
                }
            }
        }
        if !self.mobile_background
            && rotate_cover
            && let Some(slot) = protected_keys
                .iter()
                .filter(|slot| !promoted_keys.contains(slot))
                .filter(|slot| !session_busy(serving, **slot, sessions.get(*slot), now))
                .max_by(|a, b| self.book.compare_priority(a.0, b.0))
                .copied()
            && kept > base.saturating_sub(reserve)
            && let Some(entry) = sessions.get_mut(&slot)
        {
            entry.visit = true;
            kept = kept.saturating_sub(1);
            self.protected_rotating = true;
        }
        let mut visits = 0;
        for slot in &self.budget_slots {
            if self.uncatalogued_rooms.contains(&slot.0) || Some(slot.0) == on_screen {
                continue;
            }
            if let Some(entry) = sessions.get(slot)
                && entry.visit
            {
                if session_busy(serving, *slot, Some(entry), now) {
                    continue;
                }
                let status = entry.handle.exchange_status();
                if (self.mobile_background && !self.maintenance.is_active(slot_key(slot)))
                    || status == sync::OpeningStatus::Complete
                    || status == sync::OpeningStatus::Invalid
                    || (matches!(
                        status,
                        sync::OpeningStatus::Partial | sync::OpeningStatus::Advertised
                    ) && now.duration_since(entry.established) >= Duration::from_secs(60))
                    || visits >= 2
                    || kept + visits >= 48
                {
                    victims.push(*slot);
                    if protected_keys.contains(slot) {
                        self.protected_rotating = true;
                    }
                } else {
                    visits += 1;
                }
            }
        }
        self.effective_limit = base.max(kept + visits).min(48);
        let mut changed = BTreeSet::new();
        victims.sort();
        victims.dedup();
        for slot in victims {
            if let Some(entry) = sessions.remove(&slot) {
                tracing::info!(
                    room = ?slot.0,
                    peer = ?slot.1,
                    outbound = entry.outbound,
                    lasted = ?entry.established.elapsed(),
                    reason = if entry.visit { "visit_done" } else { "over_budget" },
                    on_screen = ?on_screen,
                    "scoped session runtime: ending an off-screen session the budget does not keep"
                );
                let visit = entry.visit.then_some(slot_key(&slot));
                if !entry.handle.retire(false, visit) && entry.visit {
                    self.note_visit_end(slot_key(&slot), false, Instant::now());
                }
                changed.insert(slot.0);
                self.budget_slots.remove(&slot);
            }
        }
        self.budget_slots.retain(|slot| {
            sessions.contains_key(slot) && !self.uncatalogued_rooms.contains(&slot.0)
        });
        changed
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Target selection compares protected and preferred work with existing, selected and in-flight sessions."
    )]
    pub(super) fn filter_targets(
        &mut self,
        app: &Arc<HubApp>,
        targets: Vec<SessionKey>,
        protected: &BTreeSet<SessionKey>,
        preferred: &BTreeSet<SessionKey>,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        selected_sessions: &BTreeMap<SessionSlot, SessionEntry>,
        in_flight: &BTreeSet<SessionKey>,
    ) -> Vec<SessionKey> {
        let Some(plan) = self.requested.as_ref().filter(|plan| !plan.headless) else {
            return targets;
        };
        let on_screen = self.on_screen(app);
        let base = plan.off_screen_limit.min(48);
        let protected_reserve = usize::from(self.inputs.len() > plan.rooms.len()) * 2;
        let reserve =
            protected_reserve.max(usize::from(base <= 24 && self.maintenance.needs_reserve()) * 2);
        let mut ranked = targets;
        let visiting: BTreeSet<_> = ranked
            .iter()
            .filter_map(|key| {
                (Some(key.0) != on_screen
                    && !self.uncatalogued_rooms.contains(&key.0)
                    && self.inputs.contains_key(&key.0)
                    && !plan.rooms.contains_key(&key.0))
                .then_some(key.0)
            })
            .collect();
        let service_at = |room: &RoomId| {
            self.last_visit
                .get(room)
                .into_iter()
                .chain(self.visit_started_at.get(room))
                .max()
        };
        ranked.sort_by(|a, b| {
            let a_visit = visiting.contains(&a.0);
            let b_visit = visiting.contains(&b.0);
            self.book
                .compare_priority_group(a.0, b.0)
                .then_with(|| a_visit.cmp(&b_visit))
                .then_with(|| {
                    if a_visit {
                        service_at(&a.0).cmp(&service_at(&b.0))
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| self.book.compare_priority(a.0, b.0))
                .then_with(|| preferred.contains(b).cmp(&preferred.contains(a)))
                .then_with(|| a.1.cmp(&b.1))
        });
        ranked.dedup();
        let mut counts = BTreeMap::<RoomId, usize>::new();
        let mut total = 0;
        let mut visits = 0;
        for slot in &self.budget_slots {
            if let Some(entry) = sessions.get(slot).or_else(|| selected_sessions.get(slot))
                && !entry.handle.is_finished()
                && Some(slot.0) != on_screen
            {
                total += 1;
                *counts.entry(slot.0).or_default() += 1;
                if entry.visit {
                    visits += 1;
                }
            }
        }
        for key in in_flight {
            if self.maintenance.is_active(*key) {
                visits += 1;
            }
            if !self.uncatalogued_rooms.contains(&key.0) && Some(key.0) != on_screen {
                total += 1;
                *counts.entry(key.0).or_default() += 1;
                if self
                    .allocation(app, key.0)
                    .is_some_and(|allocation| allocation.visit_only)
                    && !self.maintenance.is_active(*key)
                {
                    visits += 1;
                }
            }
        }
        let mut accepted = Vec::new();
        for key in ranked {
            if Some(key.0) == on_screen || self.uncatalogued_rooms.contains(&key.0) {
                accepted.push(key);
                continue;
            }
            let Some(allocation) = self.allocation(app, key.0) else {
                continue;
            };
            let count = counts.entry(key.0).or_default();
            let retry_ready = self
                .visit_retry_until
                .get(&key.0)
                .is_none_or(|until| Instant::now() >= *until);
            let maintenance = self.maintenance.is_proposed(key);
            let allow = if maintenance {
                retry_ready && maintenance_admission(base, total, visits)
            } else if protected.contains(&key) {
                retry_ready
                    && total < 48usize.saturating_sub(protected_reserve)
                    && self
                        .last_visit
                        .get(&key.0)
                        .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
            } else if allocation.visit_only {
                plan.allow_visits
                    && retry_ready
                    && visits < 2
                    && *count == 0
                    && total < 48
                    && self
                        .last_visit
                        .get(&key.0)
                        .is_none_or(|at| at.elapsed() >= self.visit_period(key.0))
            } else {
                *count < allocation.total_persistent_limit && total < base.saturating_sub(reserve)
            };
            if allow {
                total += 1;
                *count += 1;
                if allocation.visit_only || maintenance {
                    visits += 1;
                    // Selection precedes dial-token admission; a deferred
                    // target is not an attempted or completed visit.
                }
                accepted.push(key);
            } else if protected.contains(&key) {
                self.protected_rotating = true;
            }
        }
        self.effective_limit = base.max(total).min(48);
        accepted
    }

    pub(super) fn note_visit_started(&mut self, room: RoomId, now: Instant) {
        if self.inputs.contains_key(&room) {
            self.visit_started_at.insert(room, now);
        }
    }

    pub(super) fn note_visit_end(&mut self, key: SessionKey, complete: bool, now: Instant) {
        match self.maintenance.finish(key, complete) {
            Some(Some(outcome)) => self.note_maintenance_end(key.0, outcome, now),
            Some(None) => {}
            None => self.record_visit_end(key.0, complete, now),
        }
    }

    fn note_maintenance_end(
        &mut self,
        room: RoomId,
        (complete, revision): (bool, Option<u64>),
        now: Instant,
    ) {
        if complete
            && let Some(revision) = revision
            && self.inputs.contains_key(&room)
            && self.requested.as_ref().is_some_and(|plan| {
                !plan.headless
                    && plan.rooms.get(&room).is_some_and(|allocation| {
                        !allocation.visit_only && allocation.total_persistent_limit != usize::MAX
                    })
            })
        {
            self.covered_activity_revisions.insert(room, revision);
        }
        if complete
            && self
                .signals
                .get(&room)
                .map(|signal| signal.activity_revision)
                == revision
        {
            self.maintenance_dirty.remove(&room);
            self.note_maintenance_idle(room);
        }
        self.record_visit_end(room, complete, now);
    }

    /// `room` has no uncovered activity left: its next early round waits one
    /// floor again, however many came in a row before.
    fn note_maintenance_idle(&mut self, room: RoomId) {
        if let Some(early) = self.early_rounds.get_mut(&room) {
            early.streak = 1;
        }
    }

    fn record_visit_end(&mut self, room: RoomId, complete: bool, now: Instant) {
        if !self.inputs.contains_key(&room) {
            return;
        }
        if complete {
            self.completed_visits = self.completed_visits.saturating_add(1);
            self.last_visit.insert(room, now);
            self.visit_retry_until.remove(&room);
        } else {
            self.failed_visits = self.failed_visits.saturating_add(1);
            self.visit_retry_until
                .insert(room, now + Duration::from_secs(10));
        }
    }

    pub(super) fn refresh(&mut self, app: &Arc<HubApp>, room: RoomId) {
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        let state = governance::state(app, room).ok();
        if app
            .scoped_rooms()
            .local_account_id()
            .ok()
            .is_some_and(|local| {
                state
                    .as_ref()
                    .is_some_and(|state| state.has_joined(local) && !state.is_member(local))
            })
        {
            // A proved ended incarnation cannot retain visit/retry metadata.
            if let Some(until) = self
                .signals
                .get(&room)
                .and_then(|signal| signal.pending_until)
            {
                self.pending_deadlines.remove(&(until, room));
            }
            self.signals.remove(&room);
            self.inputs.remove(&room);
            self.book.remove(room);
            self.last_visit.remove(&room);
            self.visit_started_at.remove(&room);
            self.visit_retry_until.remove(&room);
            self.covered_activity_revisions.remove(&room);
            self.early_rounds.remove(&room);
            self.visitable_rooms.remove(&room);
            self.unread_available.remove(&room);
            self.uncatalogued_rooms.remove(&room);
            self.allocation_changes.insert(room);
            self.record_plan(app);
            return;
        }
        let signal = self.signals.entry(room).or_default();
        let native_count = state.map(|state| state.member_count());
        let siblings = app
            .scoped_rooms()
            .local_account_id()
            .ok()
            .and_then(|local| {
                app.scoped_rooms()
                    .peer_active_endpoint_ids(room, local)
                    .ok()
            })
            .is_some_and(|endpoints| endpoints.len() > 1);
        if native_count.is_none_or(|count| count > 1) || siblings {
            self.visitable_rooms.insert(room);
        } else {
            self.visitable_rooms.remove(&room);
        }
        let notification = match app
            .scoped_room_runtime
            .session_priorities()
            .notification_level(room, native_count)
        {
            EffectiveSessionNotificationLevel::All => NotificationPriority::All,
            EffectiveSessionNotificationLevel::Mentions => NotificationPriority::Mentions,
            EffectiveSessionNotificationLevel::Nothing => NotificationPriority::Nothing,
        };
        let mut unread = false;
        let mut unread_available = true;
        if let (Ok(local), Ok(state), Ok(channels)) = (
            app.scoped_rooms().local_account_id(),
            governance::state(app, room),
            app.scoped_rooms().channels(room),
        ) {
            for channel in channels {
                if app
                    .scoped_room_runtime
                    .session_priorities()
                    .channel_muted(room, channel.channel_id)
                {
                    continue;
                }
                if let Some(history) = state.channel_history(local, channel.channel_id) {
                    match app.scoped_rooms().unread_mentions(
                        room,
                        channel.channel_id,
                        local,
                        history,
                    ) {
                        Ok((count, partial)) => {
                            unread |= count > 0;
                            unread_available &= !partial;
                        }
                        Err(_) => unread_available = false,
                    }
                }
            }
        } else {
            unread_available = false;
        }
        if unread_available {
            self.unread_available.insert(room);
        } else {
            self.unread_available.remove(&room);
        }
        let call_active = app.scoped_room_runtime.group_calls().active(room);
        let input = RoomPriorityInput {
            room_id: room,
            pending_mention: call_active
                || (notification != NotificationPriority::Nothing
                    && signal
                        .pending_until
                        .is_some_and(|until| until > Instant::now())
                    && signal.pending_channel.is_none_or(|channel| {
                        !app.scoped_room_runtime
                            .session_priorities()
                            .channel_muted(room, channel)
                    })),
            unread_mention: notification != NotificationPriority::Nothing && unread,
            mirrored: app.scoped_rooms().is_mirrored(room) || signal.mirrored,
            notification,
            last_activity: signal.activity,
            call_active,
        };
        if self.book.upsert(input).is_err() {
            self.failed = true;
            return;
        }
        if self.book.room_ids_from(room, 1).next() != Some(room) {
            self.failed = true;
            return;
        }
        self.inputs.insert(room, input);
        self.record_plan(app);
    }
    pub(super) fn push_wake(&mut self) {
        self.last_visit.clear();
        self.maintenance_dirty.extend(self.inputs.keys().copied());
    }
    pub(super) fn activity(&mut self, app: &Arc<HubApp>, room: RoomId) {
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        let signal = self.signals.entry(room).or_default();
        signal.activity = Some(Instant::now());
        signal.activity_revision = signal.activity_revision.wrapping_add(1);
        self.refresh(app, room);
        if self.allocation(app, room).is_some_and(|allocation| {
            !allocation.visit_only && allocation.total_persistent_limit != usize::MAX
        }) {
            self.maintenance_dirty.insert(room);
        }
    }
    pub(super) fn notice(
        &mut self,
        app: &Arc<HubApp>,
        room: RoomId,
        channel: RoomChannelId,
        operation: RoomOperationId,
    ) {
        if app
            .scoped_room_runtime
            .session_priorities()
            .channel_muted(room, channel)
        {
            return;
        }
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        let signal = self.signals.entry(room).or_default();
        if signal.last_notice == Some(operation) {
            return;
        }
        signal.last_notice = Some(operation);
        if let Some(old) = signal.pending_until {
            self.pending_deadlines.remove(&(old, room));
        }
        let until = Instant::now() + PENDING_NOTICE_LIFETIME;
        signal.pending_until = Some(until);
        signal.pending_channel = Some(channel);
        self.pending_deadlines.insert((until, room));
        self.refresh(app, room);
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(super) fn mirror(&mut self, app: &Arc<HubApp>, room: RoomId, mirrored: bool) {
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        self.signals.entry(room).or_default().mirrored = mirrored;
        self.refresh(app, room);
    }
    pub(super) fn next_due(&self) -> Option<Instant> {
        self.pending_deadlines.first().map(|(until, _)| *until)
    }
    pub(super) fn expire(&mut self, app: &Arc<HubApp>) {
        for _ in 0..256 {
            let Some((until, room)) = self.pending_deadlines.first().copied() else {
                break;
            };
            if until > Instant::now() {
                break;
            }
            self.pending_deadlines.pop_first();
            if let Some(signal) = self.signals.get_mut(&room)
                && signal.pending_until == Some(until)
            {
                signal.pending_until = None;
                signal.pending_channel = None;
                self.refresh(app, room);
            }
        }
    }
    pub(super) fn observe(
        &mut self,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        rooms: &BTreeSet<RoomId>,
        on_screen: Option<RoomId>,
    ) {
        for room in rooms {
            let (first, last) = room_session_bounds(*room);
            let uncatalogued = Some(*room) != on_screen
                && sessions.range(first..=last).any(|(_, entry)| {
                    !entry.handle.is_finished()
                        && (entry.handle.opening_status() == sync::OpeningStatus::CapacityFallback
                            || (entry.handle.opening_status() == sync::OpeningStatus::Unknown
                                && entry.established.elapsed() >= Duration::from_secs(30)))
                });
            if uncatalogued {
                self.uncatalogued_rooms.insert(*room);
            } else {
                self.uncatalogued_rooms.remove(room);
            }
            if self.requested.as_ref().is_some_and(|plan| !plan.headless) && !self.failed {
                self.budget_slots.retain(|slot| slot.0 != *room);
                for (slot, entry) in sessions.range(first..=last) {
                    if !entry.handle.is_finished() && !uncatalogued {
                        self.budget_slots.insert(*slot);
                    }
                }
            } else {
                self.budget_slots.clear();
            }
            let count = sessions
                .range(first..=last)
                .filter(|(_, entry)| !entry.handle.is_finished())
                .count();
            let old = self.live_counts.get(room).copied().unwrap_or(0);
            self.live_total = self.live_total.saturating_sub(old) + count;
            if count == 0 {
                self.live_counts.remove(room);
            } else {
                self.live_counts.insert(*room, count);
            }
        }
        self.peak = self.peak.max(
            self.live_total.saturating_sub(
                on_screen
                    .and_then(|room| self.live_counts.get(&room).copied())
                    .unwrap_or(0),
            ),
        );
    }
    fn computed(&self, context: BudgetContext) -> Result<BudgetPlan, SessionBudgetFallback> {
        if !context.told && !context.background {
            return Err(SessionBudgetFallback::HeadlessCompatibility);
        }
        if self.failed {
            return Err(SessionBudgetFallback::BudgetComputationFailed);
        }
        let plan = self
            .book
            .plan(context)
            .map_err(|_| SessionBudgetFallback::BudgetComputationFailed)?;
        Ok(plan)
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(super) fn snapshot(
        &mut self,
        app: &Arc<HubApp>,
        fanout: usize,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        in_flight: &HashMap<tokio::task::Id, SessionKey>,
        probe: Option<RoomId>,
    ) -> SessionBudgetSnapshot {
        let on_screen = self.on_screen(app);
        debug_assert_eq!(self.full_target, fanout);
        self.record_plan(app);
        let raw_plan = self.requested.as_ref();
        let fallback = self
            .cached_fallback
            .unwrap_or(SessionBudgetFallback::BudgetComputationFailed);
        // Diagnostic queries count real handles, including directions/siblings/covers. They
        // are outside the production reconcile path and never assert an activated cap.
        let (on_screen_live, off_screen_live) = sessions
            .iter()
            .filter(|(_, entry)| !entry.handle.is_finished())
            .fold((0, 0), |(on, off), (slot, _)| {
                if Some(slot.0) == on_screen {
                    (on + 1, off)
                } else {
                    (on, off + 1)
                }
            });
        self.peak = self.peak.max(off_screen_live);
        let mut planned: Vec<_> = raw_plan
            .into_iter()
            .flat_map(|plan| plan.rooms.keys().copied())
            .collect();
        planned.sort_by(|left, right| self.book.compare_priority(*left, *right));
        // The bounded cursor also makes the native index inspectable without a full room scan.
        let indexed = self
            .book
            .room_ids_from(RoomId::from_bytes([0; 32]), PRIORITY_ROOM_CAP)
            .count();
        let pending = sessions
            .iter()
            .filter(|(slot, entry)| {
                Some(slot.0) != on_screen
                    && !entry.handle.is_finished()
                    && !self.uncatalogued_rooms.contains(&slot.0)
                    && matches!(
                        entry.handle.opening_status(),
                        sync::OpeningStatus::Unknown | sync::OpeningStatus::Partial
                    )
            })
            .count();
        let visits = sessions
            .values()
            .filter(|entry| entry.visit && !entry.handle.is_finished())
            .count();
        let capacity_rooms: BTreeSet<_> = sessions
            .iter()
            .filter(|(slot, entry)| {
                Some(slot.0) != on_screen
                    && !entry.handle.is_finished()
                    && entry.handle.opening_status() == sync::OpeningStatus::CapacityFallback
            })
            .map(|(slot, _)| slot.0)
            .collect();
        let capacity_sessions = sessions
            .iter()
            .filter(|(slot, entry)| {
                Some(slot.0) != on_screen
                    && !entry.handle.is_finished()
                    && entry.handle.opening_status() == sync::OpeningStatus::CapacityFallback
            })
            .count();
        let limit = self
            .effective_limit
            .max(raw_plan.map(|plan| plan.off_screen_limit).unwrap_or(0))
            .min(48);
        let off_screen_in_flight = in_flight
            .values()
            .filter(|key| Some(key.0) != on_screen)
            .count();
        let within_limit = off_screen_live.saturating_add(off_screen_in_flight) <= limit;
        let now = Instant::now();
        let overdue: Vec<_> = self
            .inputs
            .iter()
            .filter(|(room, _)| {
                self.visitable_rooms.contains(*room)
                    && !self.uncatalogued_rooms.contains(*room)
                    && self
                        .allocation(app, **room)
                        .is_some_and(|allocation| allocation.visit_only)
            })
            .filter_map(|(room, input)| {
                let period =
                    Duration::from_secs(if input.notification == NotificationPriority::All {
                        10
                    } else {
                        60
                    });
                self.last_visit
                    .get(room)
                    .copied()
                    .or(self.first_plan_at)
                    .and_then(|at| now.saturating_duration_since(at).checked_sub(period))
                    .filter(|late| !late.is_zero())
            })
            .collect();
        SessionBudgetSnapshot {
            budget_enforced: raw_plan.is_some_and(|plan| !plan.headless)
                && !self.failed
                && self.uncatalogued_rooms.is_empty()
                && capacity_sessions == 0
                && pending == 0
                && !self.pinned_overflow
                && within_limit,
            unread_signal_available: raw_plan.is_some_and(|plan| !plan.headless)
                && !self.inputs.is_empty()
                && self
                    .inputs
                    .keys()
                    .all(|room| self.unread_available.contains(room)),
            fallback: if capacity_sessions > 0 {
                SessionBudgetFallback::CatalogCapacity
            } else if !self.uncatalogued_rooms.is_empty() {
                SessionBudgetFallback::CatalogUnavailable
            } else if self.pinned_overflow {
                SessionBudgetFallback::ActiveServiceOverflow
            } else if pending > 0 {
                SessionBudgetFallback::CatalogPending
            } else if !within_limit {
                SessionBudgetFallback::TransientAdmission
            } else if self.protected_rotating {
                SessionBudgetFallback::ProtectedCoverRotating
            } else {
                fallback
            },
            requested_off_screen_limit: limit,
            off_screen_live,
            on_screen_live,
            observed_peak_off_screen: self.peak,
            in_flight: in_flight.len(),
            indexed_rooms: indexed,
            planned_persistent_rooms: planned.len(),
            planned_persistent_slots: self.requested_slots,
            room_priority: probe.and_then(|room| self.inputs.get(&room).copied()),
            uncatalogued_rooms: self.uncatalogued_rooms.difference(&capacity_rooms).count(),
            catalog_pending_sessions: pending,
            catalog_capacity_sessions: capacity_sessions,
            visits_live: visits,
            failed_visits: self.failed_visits,
            completed_visits: self.completed_visits,
            room_last_completed_visit_at: probe
                .and_then(|room| self.last_visit.get(&room).copied()),
            protected_rotating: self.protected_rotating,
            overdue_visits: overdue.len(),
            oldest_visit_overdue_ms: overdue
                .iter()
                .map(|late| late.as_millis().min(u128::from(u64::MAX)) as u64)
                .max()
                .unwrap_or(0),
            maintenance_dirty_rooms: self.maintenance_dirty.len(),
            maintenance_rounds: self.maintenance.round_count(),
            visit_retries_pending: self
                .visit_retry_until
                .values()
                .filter(|until| now < **until)
                .count(),
            empty_maintenance_rounds: self.empty_rounds,
        }
    }
}

// Test removal against the physical cover including this prospective reader.
// Merely passing the permanent set would call every third reader "needed".
fn private_cover_needs_session(
    cover: &PrivateChannelCover,
    permanent: &BTreeSet<AccountId>,
    peer: AccountId,
    maintenance: bool,
) -> bool {
    if maintenance {
        let mut prospective = permanent.clone();
        prospective.insert(peer);
        cover.needs(&prospective, peer)
    } else {
        cover.needs(permanent, peer)
    }
}

// An opening round retains the persistent graph. Its at most two temporary
// handles use real headroom under the ordinary cap, never the protected ceiling.
fn maintenance_admission(base: usize, total: usize, visits: usize) -> bool {
    visits < 2 && total < base.min(24)
}

impl PriorityRuntime {
    fn uncovered_activity(&self, room: RoomId) -> bool {
        self.maintenance_dirty.contains(&room)
            && self.signals.get(&room).is_some_and(|signal| {
                signal.activity.is_some()
                    && self.covered_activity_revisions.get(&room) != Some(&signal.activity_revision)
            })
    }

    fn visit_period_elapsed(&self, room: RoomId, now: Instant) -> bool {
        self.last_visit
            .get(&room)
            .is_none_or(|at| now.duration_since(*at) >= self.visit_period(room))
    }

    fn early_round_ready(&self, room: RoomId, now: Instant) -> bool {
        self.early_rounds.get(&room).is_none_or(|early| {
            let doublings = early.streak.saturating_sub(1).min(EARLY_ROUND_DOUBLINGS);
            now.duration_since(early.at) >= self.visit_period(room) * (1 << doublings)
        })
    }

    fn visit_floor_ready(&self, room: RoomId, now: Instant, maintenance: bool) -> bool {
        // A completed opening covered one Activity revision. Fresh uncovered
        // work can start one more bounded round inside the time floor, still
        // sharing dial credit and retry backoff; a further early round waits a
        // whole floor after that one began, twice that after two in a row,
        // and so on until the room goes idle. Constant traffic therefore
        // falls back to the time floor instead of chaining rounds back to
        // back. Ordinary visits keep their existing time floor.
        self.visit_period_elapsed(room, now)
            || (maintenance && self.uncovered_activity(room) && self.early_round_ready(room, now))
    }

    /// Prepares `room`'s round, charging its early-round credit when only
    /// uncovered activity, not the time floor, made a new round due.
    fn begin_maintenance_round(
        &mut self,
        room: RoomId,
        state: Arc<GovernanceState>,
        local: AccountId,
        now: Instant,
    ) {
        if !self.maintenance.contains(room) && !self.visit_period_elapsed(room, now) {
            let streak = self
                .early_rounds
                .get(&room)
                .map_or(1, |early| early.streak.saturating_add(1));
            self.early_rounds
                .insert(room, EarlyRound { at: now, streak });
        }
        self.maintenance.prepare(
            room,
            state,
            local,
            self.signals
                .get(&room)
                .map(|signal| signal.activity_revision),
            now,
        );
    }

    fn maintenance_due(&self, room: RoomId, now: Instant) -> bool {
        self.maintenance.contains(room)
            || (self.maintenance_dirty.contains(&room)
                && self.visit_floor_ready(room, now, true)
                && self
                    .visit_retry_until
                    .get(&room)
                    .is_none_or(|until| now >= *until))
    }

    pub(super) fn is_maintenance_session(&self, key: SessionKey) -> bool {
        self.maintenance.is_active(key)
    }

    pub(super) fn is_maintenance_target(&self, key: SessionKey) -> bool {
        self.maintenance.is_proposed(key)
    }

    pub(super) fn note_maintenance_started(&mut self, key: SessionKey) -> bool {
        self.maintenance.start(key)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Maintenance reconciles live, selected, visiting and retiring handles under one runtime time sample."
    )]
    pub(super) fn reconcile_maintenance_handles(
        &mut self,
        app: &Arc<HubApp>,
        sessions: &mut BTreeMap<SessionSlot, SessionEntry>,
        selected: &mut BTreeMap<SessionSlot, SessionEntry>,
        flights: &HashMap<tokio::task::Id, SessionKey>,
        visiting: &BTreeSet<tokio::task::Id>,
        retiring: &BTreeSet<SessionKey>,
        now: Instant,
    ) {
        let on_screen = self.on_screen(app);
        for key in self.maintenance.active_keys() {
            if let Ok(state) = governance::state(app, key.0)
                && self.maintenance.invalidate_changed(key.0, &state)
            {
                self.covered_activity_revisions.remove(&key.0);
            }
            let eligible = Some(key.0) != on_screen
                && !self.uncatalogued_rooms.contains(&key.0)
                && self
                    .allocation(app, key.0)
                    .is_some_and(|allocation| !allocation.visit_only);
            if !eligible {
                self.maintenance.invalidate(key.0);
                self.covered_activity_revisions.remove(&key.0);
            }
            let flight = flights
                .iter()
                .any(|(id, target)| *target == key && visiting.contains(id));
            let mut live = false;
            let (first, last) = room_session_bounds(key.0);
            for (slot, entry) in sessions
                .range_mut(first..=last)
                .chain(selected.range_mut(first..=last))
            {
                if slot_key(slot) != key {
                    continue;
                }
                if Some(key.0) == on_screen || self.uncatalogued_rooms.contains(&key.0) {
                    // This handle now serves an exempt ordinary context. It is
                    // not an old maintenance completion when it eventually ends.
                    entry.visit = false;
                }
                live |= entry.visit && !entry.handle.is_finished();
            }
            if !flight && !live && !retiring.contains(&key) {
                // Policy removals bypass reap. Consume their interrupted round
                // accounting; never credit a completed authenticated opening.
                self.note_visit_end(key, false, now);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn maintenance_candidates(
        &mut self,
        app: &Arc<HubApp>,
        local: AccountId,
        blocked: &crate::scoped_room::blocks::BlockedAccounts,
        selected: &BTreeSet<RoomId>,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        selected_sessions: &BTreeMap<SessionSlot, SessionEntry>,
        in_flight: &BTreeSet<SessionKey>,
        retries: &impl RetryStore,
        now: Instant,
    ) -> Vec<SessionKey> {
        self.maintenance.clear_proposals();
        let mut candidates = Vec::new();
        for room in selected {
            let Some(allocation) = self.allocation(app, *room) else {
                continue;
            };
            if allocation.visit_only
                || allocation.total_persistent_limit == usize::MAX
                || Some(*room) == self.on_screen(app)
                || self.uncatalogued_rooms.contains(room)
                || !self.maintenance_due(*room, now)
            {
                continue;
            }
            let connected: BTreeSet<_> = sessions
                .iter()
                .chain(selected_sessions)
                .filter(|(slot, entry)| slot.0 == *room && !entry.handle.is_finished())
                .filter_map(|(slot, _)| slot.1.member())
                .collect();
            if connected.len() < allocation.total_persistent_limit {
                continue;
            }
            let Ok(state) = governance::state(app, *room) else {
                continue;
            };
            if !state.is_member(local) {
                continue;
            }
            if state.member_count() <= connected.len() + 1 {
                if !self.maintenance.contains(*room) {
                    self.maintenance_dirty.remove(room);
                    self.note_maintenance_idle(*room);
                }
                continue;
            }
            self.begin_maintenance_round(*room, Arc::clone(&state), local, now);
            if self.maintenance.expired(*room, now) {
                self.visit_retry_until
                    .insert(*room, now + Duration::from_secs(10));
                continue;
            }
            let start = self.maintenance.cursor(*room);
            let mut found = false;
            let mut last_examined = None;
            for (peer, _) in state.members_from_wrapping(start, CANDIDATE_EXAMINED_BUDGET) {
                last_examined = Some(peer);
                if peer == local
                    || blocked.contains(&peer)
                    || connected.contains(&peer)
                    || in_flight.contains(&(*room, SessionPeer::Member(peer)))
                    || self.maintenance.attempted(*room, peer)
                    || retries
                        .get(&(*room, SessionPeer::Member(peer)))
                        .is_some_and(|retry| !retry.ready(now))
                {
                    continue;
                }
                let key = (*room, SessionPeer::Member(peer));
                if self.maintenance.propose(key) {
                    candidates.push(key);
                    found = true;
                }
                if candidates.len() >= 2 {
                    return candidates;
                }
            }
            if !found {
                if let Some(peer) = last_examined {
                    self.maintenance.advance(*room, peer);
                }
                #[cfg(any(test, feature = "scale-lab"))]
                if self.maintenance.attempts(*room) == 0 {
                    self.empty_rounds = self.empty_rounds.saturating_add(1);
                }
                if let Some(outcome) = self.maintenance.exhaust(*room) {
                    self.note_maintenance_end(*room, outcome, now);
                }
            }
        }
        candidates
    }
}

#[cfg(test)]
mod maintenance_accounting_tests {
    use super::*;

    fn priority_with_activity(room: RoomId, now: Instant, revision: u64) -> PriorityRuntime {
        let mut priority = PriorityRuntime::new(5);
        let input = RoomPriorityInput {
            room_id: room,
            pending_mention: false,
            unread_mention: false,
            mirrored: false,
            notification: NotificationPriority::All,
            last_activity: Some(now),
            call_active: false,
        };
        priority.inputs.insert(room, input);
        priority.book.upsert(input).unwrap();
        priority.requested = Some(
            priority
                .book
                .plan(BudgetContext {
                    told: true,
                    on_screen: None,
                    full_outbound_target: 5,
                    background: false,
                })
                .unwrap(),
        );
        priority.signals.insert(
            room,
            RoomSignals {
                activity: Some(now),
                activity_revision: revision,
                ..RoomSignals::default()
            },
        );
        priority.maintenance_dirty.insert(room);
        priority
    }

    #[test]
    fn a_new_activity_revision_bypasses_only_the_completed_maintenance_floor() {
        let room = RoomId::from_bytes([31; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 1);
        priority.note_maintenance_end(room, (true, Some(1)), now);
        assert_eq!(priority.covered_activity_revisions.get(&room), Some(&1));
        assert!(!priority.maintenance_due(room, now));
        // Distinct admitted work can arrive at the same paused-clock instant.
        priority.signals.get_mut(&room).unwrap().activity_revision = 2;
        priority.maintenance_dirty.insert(room);
        assert!(priority.maintenance_due(room, now));
        assert!(priority.visit_floor_ready(room, now, true));
        assert!(
            !priority.visit_floor_ready(room, now, false),
            "ordinary visits keep their floor"
        );
        assert_eq!(priority.last_visit.get(&room), Some(&now));
    }

    #[test]
    fn covered_activity_keeps_its_floor_and_does_not_poll_while_idle() {
        let room = RoomId::from_bytes([32; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 1);
        priority.note_maintenance_end(room, (true, Some(1)), now);
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(100)));
        // A same-revision request has no fresh-work exemption.
        priority.maintenance_dirty.insert(room);
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(9)));
        assert!(priority.maintenance_due(room, now + Duration::from_secs(10)));
    }

    #[test]
    fn an_older_completed_revision_cannot_delay_newer_uncovered_work() {
        let room = RoomId::from_bytes([33; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 2);
        priority.note_maintenance_end(room, (true, Some(1)), now);
        assert_eq!(priority.covered_activity_revisions.get(&room), Some(&1));
        assert!(priority.maintenance_dirty.contains(&room));
        assert!(priority.maintenance_due(room, now));
        priority.note_maintenance_end(room, (true, Some(2)), now);
        assert_eq!(priority.covered_activity_revisions.get(&room), Some(&2));
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(100)));
    }

    #[test]
    fn fresh_activity_preserves_failed_round_retry_backoff() {
        let room = RoomId::from_bytes([34; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 1);
        priority.note_maintenance_end(room, (false, Some(1)), now);
        priority.signals.get_mut(&room).unwrap().activity_revision = 2;
        assert!(priority.covered_activity_revisions.is_empty());
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(9)));
        assert!(priority.maintenance_due(room, now + Duration::from_secs(10)));
    }

    /// Drives one room in `every` steps: an admission at each of the first
    /// `traffic` steps, then `quiet` steps without one; each round completes
    /// `round` after it starts, through the real due/prepare/finish accounting.
    /// Returns every round start.
    fn rounds_under_traffic(
        priority: &mut PriorityRuntime,
        room: RoomId,
        start: Instant,
        every: Duration,
        (traffic, quiet): (u32, u32),
        round: Duration,
    ) -> Vec<Instant> {
        let state = Arc::new(hub_room::GovernanceEvaluator::new(room, 1).state());
        let local = AccountId::from_bytes([0; 32]);
        let key = (room, SessionPeer::Member(AccountId::from_bytes([1; 32])));
        let mut starts = Vec::new();
        let mut finish_at = None;
        for step in 0..traffic + quiet {
            let now = start + every * step;
            if finish_at.is_some_and(|at| now >= at) {
                finish_at = None;
                assert_eq!(priority.maintenance.finish(key, true), Some(None));
                let outcome = priority.maintenance.exhaust(room).unwrap();
                priority.note_maintenance_end(room, outcome, now);
            }
            if step < traffic {
                let signal = priority.signals.get_mut(&room).unwrap();
                signal.activity = Some(now);
                signal.activity_revision = signal.activity_revision.wrapping_add(1);
                priority.maintenance_dirty.insert(room);
            }
            if finish_at.is_none() && priority.maintenance_due(room, now) {
                priority.begin_maintenance_round(room, Arc::clone(&state), local, now);
                assert!(priority.maintenance.propose(key) && priority.maintenance.start(key));
                starts.push(now);
                finish_at = Some(now + round);
            }
        }
        starts
    }

    #[test]
    fn constant_traffic_cannot_chain_maintenance_rounds() {
        let room = RoomId::from_bytes([36; 32]);
        let start = Instant::now();
        let mut priority = priority_with_activity(room, start, 0);
        // An admission every 500 ms for two minutes, then 30 s of quiet;
        // each round takes one second.
        let every = Duration::from_millis(500);
        let starts = rounds_under_traffic(
            &mut priority,
            room,
            start,
            every,
            (240, 60),
            Duration::from_secs(1),
        );
        let quiet = start + every * 240;
        let rendered: Vec<_> = starts
            .iter()
            .map(|at| at.duration_since(start).as_millis())
            .collect();
        // Fresh work right after the first completed round still gets a
        // prompt round inside the floor.
        assert!(starts.len() >= 2);
        assert!(starts[1].duration_since(starts[0]) <= Duration::from_secs(2));
        for (index, at) in starts.iter().enumerate() {
            let in_window = starts[index..]
                .iter()
                .take_while(|next| next.duration_since(*at) < Duration::from_secs(10))
                .count();
            assert!(
                in_window <= 2,
                "constant traffic chained {in_window} rounds inside one floor from {:?}: \
                 {rendered:?}",
                at.duration_since(start),
            );
        }
        let busy = starts.iter().filter(|at| **at < quiet).count();
        // Two minutes of traffic: about one round per floor, never one per
        // admission (back to back, that would be 120).
        assert!(
            busy <= 120 / 10 + 2,
            "{busy} rounds in two minutes: {rendered:?}"
        );
        // Once traffic stops, one round covers the last activity and the
        // room goes idle: nothing is dirty or due, however long it waits.
        assert!(starts.len() - busy <= 1, "{rendered:?}");
        assert!(!priority.maintenance.contains(room));
        assert!(!priority.maintenance_dirty.contains(&room));
        assert!(!priority.maintenance_due(room, quiet + Duration::from_secs(600)));
    }

    #[test]
    fn an_early_round_credit_returns_one_floor_after_it_was_spent() {
        let room = RoomId::from_bytes([37; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 1);
        let state = Arc::new(hub_room::GovernanceEvaluator::new(room, 1).state());
        let local = AccountId::from_bytes([0; 32]);
        priority.note_maintenance_end(room, (true, Some(1)), now);
        priority.signals.get_mut(&room).unwrap().activity_revision = 2;
        priority.maintenance_dirty.insert(room);
        assert!(
            priority.maintenance_due(room, now),
            "first fresh work is prompt"
        );
        priority.begin_maintenance_round(room, Arc::clone(&state), local, now);
        let spent = EarlyRound { at: now, streak: 1 };
        assert_eq!(priority.early_rounds.get(&room), Some(&spent));
        let key = (room, SessionPeer::Member(AccountId::from_bytes([1; 32])));
        assert!(priority.maintenance.propose(key) && priority.maintenance.start(key));
        assert_eq!(priority.maintenance.finish(key, true), Some(None));
        let outcome = priority.maintenance.exhaust(room).unwrap();
        assert_eq!(outcome, (true, Some(2)));
        priority.note_maintenance_end(room, outcome, now + Duration::from_secs(1));
        // More fresh work inside the same floor waits for the spent credit.
        priority.signals.get_mut(&room).unwrap().activity_revision = 3;
        priority.maintenance_dirty.insert(room);
        let later = now + Duration::from_secs(2);
        assert!(!priority.maintenance_due(room, later));
        assert!(!priority.maintenance_due(room, now + Duration::from_millis(9_999)));
        assert!(priority.maintenance_due(room, now + Duration::from_secs(10)));
        // A floor-paced round charges no early credit.
        priority.begin_maintenance_round(room, state, local, now + Duration::from_secs(11));
        assert_eq!(priority.early_rounds.get(&room), Some(&spent));
    }

    #[test]
    fn consecutive_early_rounds_back_off_until_the_room_goes_idle() {
        let room = RoomId::from_bytes([38; 32]);
        let start = Instant::now();
        let mut priority = priority_with_activity(room, start, 0);
        // Activity every 500 ms never lets a one-second round cover it all.
        let starts = rounds_under_traffic(
            &mut priority,
            room,
            start,
            Duration::from_millis(500),
            (240, 0),
            Duration::from_secs(1),
        );
        let seconds: Vec<_> = starts
            .iter()
            .map(|at| at.duration_since(start).as_secs())
            .collect();
        // Early rounds at 1, 11, 31 and 71 s wait one, two and four floors;
        // the rest are paced by the time floor after each completion.
        assert_eq!(
            seconds,
            [0, 1, 11, 22, 31, 42, 53, 64, 71, 82, 93, 104, 115]
        );
        let early = priority.early_rounds[&room];
        assert_eq!(early.at.duration_since(start), Duration::from_secs(71));
        assert_eq!(early.streak, 4);
        // A completed round covering the latest activity leaves the room
        // idle: the next fresh work waits one floor after the last early
        // round again, not eight.
        let quiet = start + Duration::from_secs(120);
        let state = Arc::new(hub_room::GovernanceEvaluator::new(room, 1).state());
        let local = AccountId::from_bytes([0; 32]);
        let key = (room, SessionPeer::Member(AccountId::from_bytes([1; 32])));
        // The round started at 115 s completed at 116 s; the floor allows
        // the next at 126 s, which covers everything left.
        assert!(!priority.maintenance.contains(room));
        assert!(!priority.maintenance_due(room, start + Duration::from_secs(125)));
        assert!(priority.maintenance_due(room, start + Duration::from_secs(126)));
        priority.begin_maintenance_round(room, state, local, start + Duration::from_secs(126));
        assert!(priority.maintenance.propose(key) && priority.maintenance.start(key));
        assert_eq!(priority.maintenance.finish(key, true), Some(None));
        let outcome = priority.maintenance.exhaust(room).unwrap();
        priority.note_maintenance_end(room, outcome, quiet + Duration::from_secs(7));
        assert!(!priority.maintenance_dirty.contains(&room));
        assert_eq!(priority.early_rounds[&room].streak, 1);
        let signal = priority.signals.get_mut(&room).unwrap();
        signal.activity_revision += 1;
        priority.maintenance_dirty.insert(room);
        assert!(
            priority.maintenance_due(room, quiet + Duration::from_secs(8)),
            "fresh work after an idle room is prompt again"
        );
    }

    #[test]
    fn ordinary_completion_and_missing_activity_cannot_claim_fresh_coverage() {
        let room = RoomId::from_bytes([35; 32]);
        let now = Instant::now();
        let mut priority = priority_with_activity(room, now, 1);
        priority.record_visit_end(room, true, now);
        assert!(priority.covered_activity_revisions.is_empty());
        assert!(priority.visit_floor_ready(room, now, true));
        priority.signals.get_mut(&room).unwrap().activity = None;
        assert!(!priority.maintenance_due(room, now));
        assert!(!priority.visit_floor_ready(room, now, false));
    }

    #[tokio::test(start_paused = true)]
    async fn completed_maintenance_reader_becomes_persistent_after_physical_cover_loss() {
        for rotating in [false, true] {
            crate::scoped_room::session_runtime_tests::with_private_reader_sessions(
                |app, room, handles| async move {
                    let now = Instant::now();
                    let mut priority = PriorityRuntime::new(5);
                    priority.activity(&app, room);
                    let state = governance::state(&app, room).unwrap();
                    let mut covers = CoverCache::default();
                    let cover = covers
                        .get(
                            &app,
                            room,
                            app.scoped_rooms().local_account_id().unwrap(),
                            &state,
                        )
                        .unwrap();
                    let retirements = Arc::new(
                        crate::scoped_room::session_runtime::SessionRetirements::default(),
                    );
                    let mut sessions = BTreeMap::new();
                    let mut slots = Vec::new();
                    for (peer, handle) in handles {
                        let slot = (room, SessionPeer::Member(peer), handle.peer_device_id());
                        slots.push(slot);
                        sessions.insert(
                            slot,
                            SessionEntry {
                                handle: crate::scoped_room::session_runtime::RuntimeSession::new(
                                    handle,
                                    &retirements,
                                ),
                                outbound: true,
                                established: now - Duration::from_secs(61),
                                visit: false,
                                joined: false,
                            },
                        );
                        priority.budget_slots.insert(slot);
                    }
                    let visitor = slots[2];
                    sessions.get_mut(&visitor).unwrap().visit = true;
                    priority.maintenance.prepare(
                        room,
                        Arc::clone(&state),
                        app.scoped_rooms().local_account_id().unwrap(),
                        Some(1),
                        now,
                    );
                    assert!(priority.maintenance.propose(slot_key(&visitor)));
                    assert!(priority.maintenance.start(slot_key(&visitor)));
                    let permanent = BTreeSet::from([
                        slots[0].1.member().unwrap(),
                        slots[1].1.member().unwrap(),
                    ]);
                    let mut prospective = permanent.clone();
                    prospective.insert(visitor.1.member().unwrap());
                    assert!(!cover.needs(&prospective, visitor.1.member().unwrap()));
                    // Device/peer policy removal closes physical connections, but
                    // does not replace this room's governance or cached audience.
                    for slot in &slots[..2] {
                        sessions.remove(slot).unwrap().handle.stop().await.unwrap();
                    }
                    assert!(Arc::ptr_eq(&state, &governance::state(&app, room).unwrap()));
                    if rotating {
                        // Force the existing protected-cover rotation branch even
                        // with this small real fixture: promotion must survive it.
                        priority.requested.as_mut().unwrap().off_screen_limit = 0;
                        priority.protected_rotating = true;
                    }
                    assert!(
                        priority
                            .maintain_budget(
                                &app,
                                &mut sessions,
                                &mut covers,
                                &ServingSessions::default()
                            )
                            .await
                            .is_empty()
                    );
                    let entry = sessions
                        .get(&visitor)
                        .expect("sole private reader remains live");
                    assert!(!entry.visit, "the required reader is persistent");
                    assert!(!entry.handle.is_finished());
                    assert!(!priority.maintenance.is_active(slot_key(&visitor)));
                    assert!(!priority.maintenance.contains(room));
                    assert!(priority.maintenance_dirty.contains(&room));
                    assert_eq!(priority.completed_visits, 0);
                    assert_eq!(priority.failed_visits, 0);
                    assert!(!priority.last_visit.contains_key(&room));
                    assert!(!priority.visit_retry_until.contains_key(&room));
                    sessions
                        .remove(&visitor)
                        .unwrap()
                        .handle
                        .stop()
                        .await
                        .unwrap();
                },
            )
            .await;
        }
    }

    #[test]
    fn a_newly_necessary_private_reader_is_kept_after_a_policy_removal() {
        let account = |value| AccountId::from_bytes([value; 32]);
        let cover = PrivateChannelCover::new(
            vec![BTreeSet::from([account(1), account(2)])],
            BTreeSet::new(),
        );
        let physical_permanent = BTreeSet::from([account(3)]); // no remaining private reader
        assert!(private_cover_needs_session(
            &cover,
            &physical_permanent,
            account(2),
            true
        ));
    }
    #[test]
    fn a_redundant_third_private_reader_remains_temporary() {
        let account = |value| AccountId::from_bytes([value; 32]);
        let cover = PrivateChannelCover::new(
            vec![BTreeSet::from([account(1), account(2), account(3)])],
            BTreeSet::new(),
        );
        let physical_permanent = BTreeSet::from([account(1), account(2)]);
        assert!(!private_cover_needs_session(
            &cover,
            &physical_permanent,
            account(3),
            true
        ));
    }
    #[test]
    fn full_ordinary_and_protected_caps_defer_maintenance() {
        assert!(!maintenance_admission(24, 24, 0));
        assert!(!maintenance_admission(24, 40, 0));
        assert!(!maintenance_admission(48, 48, 0));
        assert!(!maintenance_admission(36, 35, 0));
        assert!(!maintenance_admission(48, 24, 0));
        assert!(!maintenance_admission(24, 22, 2));
        assert!(maintenance_admission(24, 22, 0));
        assert!(maintenance_admission(24, 23, 1));
    }

    #[test]
    fn all_selected_rooms_filling_twenty_four_slots_have_no_probe_headroom() {
        let mut book = SessionPriorityBook::default();
        for value in 1..=20 {
            book.upsert(RoomPriorityInput {
                room_id: RoomId::from_bytes([value; 32]),
                pending_mention: false,
                unread_mention: false,
                mirrored: false,
                notification: NotificationPriority::All,
                last_activity: None,
                call_active: false,
            })
            .unwrap();
        }
        let plan = book
            .plan(BudgetContext {
                told: true,
                on_screen: None,
                full_outbound_target: 5,
                background: false,
            })
            .unwrap();
        assert_eq!(plan.rooms.len(), 20);
        let total: usize = plan
            .rooms
            .values()
            .map(|allocation| allocation.total_persistent_limit)
            .sum();
        assert_eq!(total, 24);
        assert_eq!(plan.off_screen_limit, 24);
        assert!(!maintenance_admission(plan.off_screen_limit, total, 0));
        assert!(maintenance_admission(plan.off_screen_limit, total - 2, 0));
    }
    #[test]
    fn later_activity_survives_an_older_authenticated_round() {
        let room = RoomId::from_bytes([7; 32]);
        let before = Instant::now();
        // Multiple admissions can share one paused-clock instant.
        let later = before;
        let mut priority = PriorityRuntime::new(5);
        priority.signals.insert(
            room,
            RoomSignals {
                activity: Some(later),
                activity_revision: 2,
                ..RoomSignals::default()
            },
        );
        priority.maintenance_dirty.insert(room);
        priority.note_maintenance_end(room, (true, Some(1)), later);
        assert!(priority.maintenance_dirty.contains(&room));
        priority.note_maintenance_end(room, (true, Some(2)), later);
        assert!(!priority.maintenance_dirty.contains(&room));
    }
    #[test]
    fn completed_activity_does_not_start_idle_maintenance() {
        let room = RoomId::from_bytes([8; 32]);
        let now = Instant::now();
        let mut priority = PriorityRuntime::new(5);
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(100)));
        priority.signals.insert(
            room,
            RoomSignals {
                activity: Some(now),
                ..RoomSignals::default()
            },
        );
        priority.maintenance_dirty.insert(room);
        assert!(priority.maintenance_due(room, now));
        priority.note_maintenance_end(room, (true, Some(0)), now);
        assert!(!priority.maintenance_due(room, now + Duration::from_secs(100)));
    }
}
