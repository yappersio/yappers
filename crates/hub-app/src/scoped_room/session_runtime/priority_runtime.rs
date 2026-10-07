//! Native priority inputs and truthful diagnostics for the parked B2 activation.
//! The existing scheduler remains authoritative until visits have a whole-round end.
use super::super::session_budget::{
    BudgetContext, BudgetPlan, NotificationPriority, RoomPriorityInput, SessionPriorityBook,
};
use super::*;
use crate::scoped_session_priorities::EffectiveSessionNotificationLevel;
use hub_core::ids::RoomChannelId;

const PRIORITY_ROOM_CAP: usize = 4096;
const PENDING_NOTICE_LIFETIME: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionBudgetFallback {
    HeadlessCompatibility,
    VisitProtocolUnavailable,
    ActivationParked,
    BudgetComputationFailed,
}
impl SessionBudgetFallback {
    #[cfg(any(test, feature = "scale-lab"))]
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::HeadlessCompatibility => "headless_compatibility",
            Self::VisitProtocolUnavailable => "visit_protocol_unavailable",
            Self::ActivationParked => "activation_parked",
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
}
#[derive(Default)]
struct RoomSignals {
    activity: Option<Instant>,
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
}
impl PriorityRuntime {
    pub(super) fn new(full_target: usize) -> Self {
        Self {
            full_target,
            ..Self::default()
        }
    }
    pub(super) fn record_plan(&mut self, app: &Arc<HubApp>) {
        let (told, on_screen) = app.scoped_room_runtime.viewing().planning_state();
        let context = BudgetContext {
            told,
            on_screen,
            full_outbound_target: self.full_target,
        };
        self.cached_fallback = Some(
            self.computed(context)
                .err()
                .unwrap_or(SessionBudgetFallback::ActivationParked),
        );
        self.requested = self.book.plan(context).ok();
        self.requested_order = self
            .requested
            .as_ref()
            .into_iter()
            .flat_map(|plan| plan.rooms.keys().copied())
            .collect();
        self.requested_order
            .sort_by(|a, b| self.book.compare_priority(*a, *b));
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

    pub(super) fn refresh(&mut self, app: &Arc<HubApp>, room: RoomId) {
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        let signal = self.signals.entry(room).or_default();
        let native_count = governance::state(app, room)
            .ok()
            .map(|state| state.member_count());
        let notification = match app
            .scoped_room_runtime
            .session_priorities()
            .notification_level(room, native_count)
        {
            EffectiveSessionNotificationLevel::All => NotificationPriority::All,
            EffectiveSessionNotificationLevel::Mentions => NotificationPriority::Mentions,
            EffectiveSessionNotificationLevel::Nothing => NotificationPriority::Nothing,
        };
        let input = RoomPriorityInput {
            room_id: room,
            pending_mention: notification != NotificationPriority::Nothing
                && signal
                    .pending_until
                    .is_some_and(|until| until > Instant::now())
                && signal.pending_channel.is_none_or(|channel| {
                    !app.scoped_room_runtime
                        .session_priorities()
                        .channel_muted(room, channel)
                }),
            unread_mention: false,
            mirrored: signal.mirrored,
            notification,
            last_activity: signal.activity,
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
    pub(super) fn activity(&mut self, app: &Arc<HubApp>, room: RoomId) {
        if !self.signals.contains_key(&room) && self.signals.len() >= PRIORITY_ROOM_CAP {
            self.failed = true;
            return;
        }
        self.signals.entry(room).or_default().activity = Some(Instant::now());
        self.refresh(app, room);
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
            if let Some(signal) = self.signals.get_mut(&room) {
                if signal.pending_until == Some(until) {
                    signal.pending_until = None;
                    signal.pending_channel = None;
                    self.refresh(app, room);
                }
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
        if !context.told {
            return Err(SessionBudgetFallback::HeadlessCompatibility);
        }
        if self.failed {
            return Err(SessionBudgetFallback::BudgetComputationFailed);
        }
        let plan = self
            .book
            .plan(context)
            .map_err(|_| SessionBudgetFallback::BudgetComputationFailed)?;
        if self.inputs.len() > plan.rooms.len() {
            return Err(SessionBudgetFallback::VisitProtocolUnavailable);
        }
        Ok(plan)
    }
    #[cfg(any(test, feature = "scale-lab"))]
    pub(super) fn snapshot(
        &mut self,
        app: &Arc<HubApp>,
        fanout: usize,
        sessions: &BTreeMap<SessionSlot, SessionEntry>,
        in_flight: usize,
        probe: Option<RoomId>,
    ) -> SessionBudgetSnapshot {
        let (_, on_screen) = app.scoped_room_runtime.viewing().planning_state();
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
        SessionBudgetSnapshot {
            budget_enforced: false,
            unread_signal_available: false,
            fallback,
            requested_off_screen_limit: raw_plan
                .as_ref()
                .map(|plan| plan.off_screen_limit)
                .unwrap_or(0),
            off_screen_live,
            on_screen_live,
            observed_peak_off_screen: self.peak,
            in_flight,
            indexed_rooms: indexed,
            planned_persistent_rooms: planned.len(),
            planned_persistent_slots: self.requested_slots,
            room_priority: probe.and_then(|room| self.inputs.get(&room).copied()),
        }
    }
}
