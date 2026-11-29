//! Event-updated off-screen session priorities. The runtime owns leases, visits and deadlines;
//! this book ranks changed rooms and allocates only the bounded active portion of the index.

use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
};

use hub_core::ids::RoomId;
use tokio::time::Instant;

const MAX_ROOMS: usize = 4_096;
const ORDINARY_BUDGET: usize = 24;
pub(super) const PROTECTED_SESSION_CEILING: usize = 48;
const MIRROR_TARGET: usize = super::viewing::MIRROR_OUTBOUND_TARGET;
/// Session slots a phone keeps while its app is suspended with "Stay connected" on: enough for
/// the Spaces the person set to every message, and no more.
const BACKGROUND_BUDGET: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationPriority {
    All,
    Mentions,
    Nothing,
}

#[cfg(feature = "scale-lab")]
impl NotificationPriority {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoomPriorityInput {
    pub room_id: RoomId,
    pub pending_mention: bool,
    pub unread_mention: bool,
    pub mirrored: bool,
    pub notification: NotificationPriority,
    pub last_activity: Option<Instant>,
    /// A group call is in progress here: the reduced profile keeps its session even when the
    /// Space is not set to every message.
    pub call_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BudgetContext {
    pub told: bool,
    pub on_screen: Option<RoomId>,
    pub full_outbound_target: usize,
    /// A phone app is suspended: no Space is on screen and only the reduced profile applies.
    pub background: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RoomAllocation {
    pub outbound_target: usize,
    /// Includes inbound, outbound and sibling persistent sessions together.
    pub total_persistent_limit: usize,
    pub priority_rank: usize,
    pub visit_only: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct BudgetPlan {
    pub headless: bool,
    pub off_screen_limit: usize,
    /// Whether Spaces outside the plan may be visited. The reduced phone profile says no:
    /// push covers mentions until the app comes back.
    pub allow_visits: bool,
    /// Active off-screen allocations and the exempt on-screen room only.
    pub rooms: BTreeMap<RoomId, RoomAllocation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BudgetError {
    RoomLimit,
    InvalidContext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PriorityKey {
    group: u8,
    activity: Reverse<Option<Instant>>,
    room_hash: [u8; 32],
    room: RoomId,
}

impl PriorityKey {
    fn of(input: RoomPriorityInput) -> Self {
        let group = if input.pending_mention || input.unread_mention {
            0
        } else if input.mirrored {
            1
        } else if input.notification == NotificationPriority::All {
            2
        } else {
            3
        };
        let mut hasher = blake3::Hasher::new_derive_key("hub.off-screen-session-priority.v1");
        hasher.update(input.room_id.as_bytes());
        Self {
            group,
            activity: Reverse(input.last_activity),
            room_hash: *hasher.finalize().as_bytes(),
            room: input.room_id,
        }
    }
}

#[derive(Default)]
pub(super) struct SessionPriorityBook {
    rooms: BTreeMap<RoomId, (RoomPriorityInput, PriorityKey)>,
    priorities: BTreeSet<PriorityKey>,
    mirrors: BTreeSet<PriorityKey>,
    ordinary: BTreeSet<PriorityKey>,
}

impl SessionPriorityBook {
    pub fn upsert(&mut self, input: RoomPriorityInput) -> Result<bool, BudgetError> {
        if self
            .rooms
            .get(&input.room_id)
            .is_some_and(|(old, _)| *old == input)
        {
            return Ok(false);
        }
        if !self.rooms.contains_key(&input.room_id) && self.rooms.len() == MAX_ROOMS {
            return Err(BudgetError::RoomLimit);
        }
        self.remove(input.room_id);
        let key = PriorityKey::of(input);
        self.priorities.insert(key);
        if input.mirrored {
            self.mirrors.insert(key);
        } else {
            self.ordinary.insert(key);
        }
        self.rooms.insert(input.room_id, (input, key));
        Ok(true)
    }

    pub fn remove(&mut self, room: RoomId) -> bool {
        let Some((input, key)) = self.rooms.remove(&room) else {
            return false;
        };
        self.priorities.remove(&key);
        if input.mirrored {
            self.mirrors.remove(&key);
        } else {
            self.ordinary.remove(&key);
        }
        true
    }

    pub fn compare_priority(&self, left: RoomId, right: RoomId) -> Ordering {
        match (self.rooms.get(&left), self.rooms.get(&right)) {
            (Some((_, left)), Some((_, right))) => left.cmp(right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => left.cmp(&right),
        }
    }

    /// Scheduling class only; visit fairness must not override mention/mirror priority.
    pub(super) fn compare_priority_group(&self, left: RoomId, right: RoomId) -> Ordering {
        match (self.rooms.get(&left), self.rooms.get(&right)) {
            (Some((_, left)), Some((_, right))) => left.group.cmp(&right.group),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }

    /// Inclusive room-id cursor with one wrap; the scan budget precedes runtime filtering.
    pub fn room_ids_from(
        &self,
        start: RoomId,
        examined_budget: usize,
    ) -> impl Iterator<Item = RoomId> + '_ {
        self.rooms
            .range(start..)
            .chain(self.rooms.range(..start))
            .map(|(room, _)| *room)
            .take(examined_budget)
    }

    pub fn plan(&self, context: BudgetContext) -> Result<BudgetPlan, BudgetError> {
        if context.full_outbound_target == 0
            || (!context.background && !context.told && context.on_screen.is_some())
            || (!context.background
                && context
                    .on_screen
                    .is_some_and(|room| !self.rooms.contains_key(&room)))
        {
            return Err(BudgetError::InvalidContext);
        }
        if context.background {
            return Ok(self.background_plan());
        }
        if !context.told {
            return Ok(BudgetPlan {
                headless: true,
                off_screen_limit: 0,
                allow_visits: false,
                rooms: BTreeMap::new(),
            });
        }
        let exempt_mirror = context.on_screen.is_some_and(|room| {
            self.rooms
                .get(&room)
                .is_some_and(|(input, _)| input.mirrored)
        });
        let mirror_count = self.mirrors.len() - usize::from(exempt_mirror);
        let limit = if mirror_count > 2 {
            mirror_count
                .checked_mul(MIRROR_TARGET)
                .and_then(|count| count.checked_add(8))
                .ok_or(BudgetError::InvalidContext)?
        } else {
            ORDINARY_BUDGET
        };
        let limit = limit.min(PROTECTED_SESSION_CEILING);
        let mut remaining = limit;
        let mut allocations = BTreeMap::new();
        let mut selected = BTreeSet::new();
        let mut ordinary_rank = 0;
        // Pending/unread mentions outrank mirror retention, including when
        // mirror claims would otherwise consume the complete hard ceiling.
        // The keys sort by group first and group 0 is exactly the mentioned rooms, so this
        // walks only those, never every Space the account holds.
        for key in self.ordinary.iter().take_while(|key| key.group == 0) {
            if Some(key.room) == context.on_screen {
                continue;
            }
            let target = (if ordinary_rank < 4 { 2 } else { 1 }).min(remaining);
            if target == 0 {
                break;
            }
            remaining -= target;
            ordinary_rank += 1;
            selected.insert(*key);
            allocations.insert(
                key.room,
                RoomAllocation {
                    outbound_target: target,
                    total_persistent_limit: target,
                    priority_rank: 0,
                    visit_only: false,
                },
            );
        }
        // Mirroring is an explicit local retention choice, so its eight-session claim is
        // reserved before ordinary rooms use the remainder. Mention priority still ranks
        // allocations and lease trimming within the selected set.
        for key in &self.mirrors {
            if Some(key.room) == context.on_screen {
                continue;
            }
            if remaining == 0 {
                break;
            }
            let target = MIRROR_TARGET.min(remaining);
            remaining -= target;
            selected.insert(*key);
            allocations.insert(
                key.room,
                RoomAllocation {
                    outbound_target: target,
                    total_persistent_limit: target,
                    priority_rank: 0,
                    visit_only: false,
                },
            );
        }
        for key in &self.ordinary {
            if Some(key.room) == context.on_screen {
                continue;
            }
            if selected.contains(key) {
                continue;
            }
            if remaining == 0 {
                break;
            }
            let wanted = if ordinary_rank < 4 { 2 } else { 1 };
            let target = wanted.min(remaining);
            remaining -= target;
            ordinary_rank += 1;
            selected.insert(*key);
            allocations.insert(
                key.room,
                RoomAllocation {
                    outbound_target: target,
                    total_persistent_limit: target,
                    priority_rank: 0,
                    visit_only: false,
                },
            );
        }
        for (rank, key) in selected.into_iter().enumerate() {
            allocations
                .get_mut(&key.room)
                .expect("selected allocation")
                .priority_rank = rank;
        }
        if let Some(room) = context.on_screen {
            let target = if self
                .rooms
                .get(&room)
                .is_some_and(|(input, _)| input.mirrored)
            {
                MIRROR_TARGET
            } else {
                context.full_outbound_target
            };
            allocations.insert(
                room,
                RoomAllocation {
                    outbound_target: target,
                    total_persistent_limit: usize::MAX,
                    priority_rank: 0,
                    visit_only: false,
                },
            );
        }
        Ok(BudgetPlan {
            headless: false,
            off_screen_limit: limit,
            allow_visits: true,
            rooms: allocations,
        })
    }

    /// The suspended-phone profile: one session for each Space set to every message, plus any
    /// Space with a call in progress, within [`BACKGROUND_BUDGET`]. No Space is on screen and
    /// nothing outside the plan is visited.
    fn background_plan(&self) -> BudgetPlan {
        // A call is never cut by the switch: every room with a call keeps its link first,
        // and only then do "every message" Spaces fill what is left of the reduced budget.
        let calls = self.priorities.iter().filter(|key| {
            self.rooms
                .get(&key.room)
                .is_some_and(|(input, _)| input.call_active)
        });
        let every_message = self.priorities.iter().filter(|key| {
            self.rooms.get(&key.room).is_some_and(|(input, _)| {
                !input.call_active && input.notification == NotificationPriority::All
            })
        });
        let call_count = calls.clone().count();
        let kept = calls.chain(every_message.take(BACKGROUND_BUDGET.saturating_sub(call_count)));
        let mut allocations = BTreeMap::new();
        for key in kept {
            allocations.insert(
                key.room,
                RoomAllocation {
                    outbound_target: 1,
                    total_persistent_limit: 1,
                    priority_rank: 0,
                    visit_only: false,
                },
            );
        }
        for (rank, allocation) in allocations.values_mut().enumerate() {
            allocation.priority_rank = rank;
        }
        BudgetPlan {
            headless: false,
            off_screen_limit: BACKGROUND_BUDGET.max(allocations.len()),
            allow_visits: false,
            rooms: allocations,
        }
    }

    pub fn allocation_for(
        &self,
        room: RoomId,
        plan: &BudgetPlan,
        context: BudgetContext,
    ) -> Option<RoomAllocation> {
        self.rooms.get(&room)?;
        if plan.headless {
            return Some(RoomAllocation {
                outbound_target: if self
                    .rooms
                    .get(&room)
                    .is_some_and(|(input, _)| input.mirrored)
                {
                    MIRROR_TARGET
                } else {
                    context.full_outbound_target
                },
                total_persistent_limit: usize::MAX,
                priority_rank: usize::MAX,
                visit_only: false,
            });
        }
        Some(plan.rooms.get(&room).copied().unwrap_or(RoomAllocation {
            outbound_target: 0,
            total_persistent_limit: 0,
            priority_rank: usize::MAX,
            visit_only: true,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(value: u32) -> RoomId {
        let mut bytes = [1; 32];
        bytes[..4].copy_from_slice(&value.to_be_bytes());
        RoomId::from_bytes(bytes)
    }
    fn input(value: u32) -> RoomPriorityInput {
        RoomPriorityInput {
            room_id: room(value),
            pending_mention: false,
            unread_mention: false,
            mirrored: false,
            notification: NotificationPriority::Mentions,
            last_activity: None,
            call_active: false,
        }
    }
    fn context() -> BudgetContext {
        BudgetContext {
            told: true,
            on_screen: None,
            full_outbound_target: 5,
            background: false,
        }
    }

    /// External review (perf #10), measured: a plan over the most rooms a book
    /// holds, none mentioned, walks only the mentioned rooms in its first pass
    /// instead of every room. Prints the time of 1,000 plans.
    #[test]
    #[ignore = "measurement: run with --ignored --nocapture"]
    fn a_plan_over_a_full_book_skips_the_unmentioned_rooms() {
        let mut book = SessionPriorityBook::default();
        for value in 0..MAX_ROOMS as u32 {
            book.upsert(input(value)).unwrap();
        }
        let started = std::time::Instant::now();
        for _ in 0..1_000 {
            let plan = book.plan(context()).unwrap();
            assert_eq!(plan.rooms.len(), 20);
        }
        println!(
            "PERF10 rooms={MAX_ROOMS} plans=1000 total_us={}",
            started.elapsed().as_micros()
        );
    }

    #[test]
    fn ordinary_allocation_spends_twenty_four_and_visits_the_rest() {
        let mut book = SessionPriorityBook::default();
        for value in 0..200 {
            book.upsert(input(value)).unwrap();
        }
        let plan = book.plan(context()).unwrap();
        assert_eq!(plan.off_screen_limit, 24);
        assert_eq!(plan.rooms.len(), 20);
        assert_eq!(
            plan.rooms
                .values()
                .map(|allocation| allocation.total_persistent_limit)
                .sum::<usize>(),
            24
        );
        assert_eq!(
            plan.rooms
                .values()
                .filter(|allocation| allocation.outbound_target == 2)
                .count(),
            4
        );
        assert_eq!(
            plan.rooms
                .values()
                .filter(|allocation| allocation.outbound_target == 1)
                .count(),
            16
        );
        let outside = *book
            .rooms
            .keys()
            .find(|room| !plan.rooms.contains_key(room))
            .unwrap();
        let allocation = book.allocation_for(outside, &plan, context()).unwrap();
        assert!(allocation.visit_only);
        assert_eq!(allocation.total_persistent_limit, 0);
    }

    #[test]
    fn priority_changes_are_point_updates_and_ties_are_room_hash_ordered() {
        let mut book = SessionPriorityBook::default();
        let now = Instant::now();
        let mut ordinary = input(1);
        ordinary.last_activity = Some(now);
        let mut all = input(2);
        all.notification = NotificationPriority::All;
        let mut mirror = input(3);
        mirror.mirrored = true;
        let mut mention = input(4);
        mention.unread_mention = true;
        for value in [ordinary, all, mirror, mention] {
            book.upsert(value).unwrap();
        }
        assert_eq!(
            book.priorities
                .iter()
                .map(|key| key.room)
                .collect::<Vec<_>>(),
            vec![room(4), room(3), room(2), room(1)]
        );
        ordinary.pending_mention = true;
        assert!(book.upsert(ordinary).unwrap());
        assert!(!book.upsert(ordinary).unwrap());
        assert_eq!(book.priorities.len(), 4);
        assert_eq!(book.compare_priority(room(1), room(4)), Ordering::Less);
        let mut reverse = SessionPriorityBook::default();
        for value in (0..40).rev() {
            reverse.upsert(input(value)).unwrap();
        }
        let mut forward = SessionPriorityBook::default();
        for value in 0..40 {
            forward.upsert(input(value)).unwrap();
        }
        assert_eq!(forward.priorities, reverse.priorities);
        assert_eq!(
            forward.plan(context()).unwrap().rooms,
            reverse.plan(context()).unwrap().rooms
        );
        assert!(book.remove(room(1)));
        assert!(!book.remove(room(1)));
        assert_eq!(book.priorities.len(), 3);
    }

    #[test]
    fn a_pending_mention_immediately_promotes_an_outside_room_and_clearing_restores_allocation() {
        let mut book = SessionPriorityBook::default();
        for value in 0..200 {
            book.upsert(input(value)).unwrap();
        }
        let before = book.plan(context()).unwrap();
        let outside = *book
            .rooms
            .keys()
            .find(|room| !before.rooms.contains_key(room))
            .unwrap();
        let last_allocated = *before
            .rooms
            .iter()
            .max_by_key(|(_, allocation)| allocation.priority_rank)
            .unwrap()
            .0;
        let mut changed = book.rooms[&outside].0;
        changed.pending_mention = true;
        assert!(book.upsert(changed).unwrap());
        let promoted = book.plan(context()).unwrap();
        assert_eq!(promoted.rooms[&outside].priority_rank, 0);
        assert_eq!(promoted.rooms[&outside].outbound_target, 2);
        assert!(!promoted.rooms[&outside].visit_only);
        let displaced = book
            .allocation_for(last_allocated, &promoted, context())
            .unwrap();
        assert!(displaced.visit_only);
        assert_eq!(displaced.total_persistent_limit, 0);
        assert_eq!(
            promoted
                .rooms
                .values()
                .map(|allocation| allocation.total_persistent_limit)
                .sum::<usize>(),
            24
        );
        changed.pending_mention = false;
        assert!(book.upsert(changed).unwrap());
        let restored = book.plan(context()).unwrap();
        assert_eq!(restored.rooms, before.rooms);
        assert!(
            book.allocation_for(outside, &restored, context())
                .unwrap()
                .visit_only
        );
    }

    #[test]
    fn on_screen_is_exempt_and_headless_uses_the_existing_full_target() {
        let mut book = SessionPriorityBook::default();
        for value in 0..40 {
            book.upsert(input(value)).unwrap();
        }
        let mut viewed = context();
        viewed.on_screen = Some(room(39));
        let plan = book.plan(viewed).unwrap();
        assert_eq!(plan.rooms[&room(39)].outbound_target, 5);
        assert_eq!(plan.rooms[&room(39)].total_persistent_limit, usize::MAX);
        assert_eq!(
            plan.rooms
                .iter()
                .filter(|(key, _)| **key != room(39))
                .map(|(_, allocation)| allocation.total_persistent_limit)
                .sum::<usize>(),
            24
        );
        let mut headless = context();
        headless.told = false;
        let plan = book.plan(headless).unwrap();
        assert!(plan.headless);
        assert!(plan.rooms.is_empty());
        let allocation = book.allocation_for(room(39), &plan, headless).unwrap();
        assert_eq!(allocation.outbound_target, 5);
        assert_eq!(allocation.total_persistent_limit, usize::MAX);
        assert!(!allocation.visit_only);
    }

    #[test]
    fn a_background_plan_keeps_only_every_message_spaces_and_calls_without_visits() {
        let mut book = SessionPriorityBook::default();
        for value in 0..10 {
            let mut entry = input(value);
            entry.notification = if value < 4 {
                NotificationPriority::All
            } else {
                NotificationPriority::Mentions
            };
            entry.call_active = value == 5;
            book.upsert(entry).unwrap();
        }
        let mut background = context();
        background.background = true;
        background.on_screen = Some(room(9));
        let plan = book.plan(background).unwrap();
        assert_eq!(plan.off_screen_limit, BACKGROUND_BUDGET);
        assert!(!plan.allow_visits);
        assert!(plan.rooms.contains_key(&room(5)), "a call keeps its link");
        for value in [0, 1, 2, 3, 5] {
            assert_eq!(plan.rooms[&room(value)].total_persistent_limit, 1);
            assert_eq!(plan.rooms[&room(value)].outbound_target, 1);
        }
        assert_eq!(
            plan.rooms
                .values()
                .map(|allocation| allocation.total_persistent_limit)
                .sum::<usize>(),
            5
        );
        assert!(
            !plan.rooms.contains_key(&room(9)),
            "a Space on screen before the app went away is not exempt"
        );
        assert!(
            book.allocation_for(room(9), &plan, background)
                .unwrap()
                .visit_only
        );
        let mut untold = background;
        untold.told = false;
        let plan = book.plan(untold).unwrap();
        assert!(
            !plan.headless && plan.rooms.len() == 5,
            "a phone that never told the runtime its screen still gets the reduced profile"
        );
    }

    #[test]
    fn a_background_plan_keeps_a_call_beyond_the_reduced_budget() {
        let mut book = SessionPriorityBook::default();
        for value in 0..10 {
            let mut entry = input(value);
            entry.notification = NotificationPriority::All;
            entry.call_active = value == 9;
            book.upsert(entry).unwrap();
        }
        let mut background = context();
        background.background = true;
        let plan = book.plan(background).unwrap();
        assert!(plan.rooms.contains_key(&room(9)), "the call keeps its link");
        assert_eq!(plan.rooms.len(), BACKGROUND_BUDGET);
        assert!(!plan.allow_visits);
    }

    #[test]
    fn a_background_plan_spends_the_reduced_budget_on_six_every_message_spaces() {
        let mut book = SessionPriorityBook::default();
        for value in 0..10 {
            let mut entry = input(value);
            entry.notification = NotificationPriority::All;
            book.upsert(entry).unwrap();
        }
        let mut background = context();
        background.background = true;
        let plan = book.plan(background).unwrap();
        assert_eq!(plan.off_screen_limit, BACKGROUND_BUDGET);
        assert_eq!(plan.rooms.len(), BACKGROUND_BUDGET);
        assert_eq!(
            plan.rooms
                .values()
                .map(|allocation| allocation.total_persistent_limit)
                .sum::<usize>(),
            BACKGROUND_BUDGET
        );
        assert!(!plan.allow_visits);
    }

    #[test]
    fn mirrors_claim_eight_each_and_expand_only_past_two_off_screen_mirrors() {
        for mirrors in [0, 1, 2, 3, 4] {
            let mut book = SessionPriorityBook::default();
            for value in 0..40 {
                let mut room = input(value);
                room.mirrored = value < mirrors;
                book.upsert(room).unwrap();
            }
            let plan = book.plan(context()).unwrap();
            assert_eq!(
                plan.off_screen_limit,
                if mirrors > 2 {
                    mirrors as usize * 8 + 8
                } else {
                    24
                }
            );
            for value in 0..mirrors {
                assert_eq!(plan.rooms[&room(value)].outbound_target, 8);
            }
            assert_eq!(
                plan.rooms
                    .values()
                    .map(|allocation| allocation.total_persistent_limit)
                    .sum::<usize>(),
                plan.off_screen_limit
            );
        }
        let mut book = SessionPriorityBook::default();
        for value in 0..3 {
            let mut entry = input(value);
            entry.mirrored = true;
            book.upsert(entry).unwrap();
        }
        let mut viewed = context();
        viewed.on_screen = Some(room(0));
        let plan = book.plan(viewed).unwrap();
        assert_eq!(plan.off_screen_limit, 24);
        assert_eq!(plan.rooms[&room(0)].outbound_target, 8);
    }

    #[test]
    fn room_cursor_is_inclusive_wrapped_and_bounded_before_filtering() {
        let mut book = SessionPriorityBook::default();
        for value in 0..5 {
            book.upsert(input(value)).unwrap();
        }
        assert_eq!(
            book.room_ids_from(room(3), 8).collect::<Vec<_>>(),
            vec![room(3), room(4), room(0), room(1), room(2)]
        );
        let mut examined = 0;
        assert_eq!(
            book.room_ids_from(room(3), 3)
                .filter(|_| {
                    examined += 1;
                    false
                })
                .take(2)
                .count(),
            0
        );
        assert_eq!(examined, 3);
        assert!(book.room_ids_from(room(0), 0).next().is_none());
    }

    #[test]
    fn room_limit_and_invalid_context_do_not_mutate_or_allocate() {
        let mut book = SessionPriorityBook::default();
        for value in 0..MAX_ROOMS as u32 {
            book.upsert(input(value)).unwrap();
        }
        assert_eq!(
            book.upsert(input(MAX_ROOMS as u32)),
            Err(BudgetError::RoomLimit)
        );
        let mut update = input(0);
        update.pending_mention = true;
        assert!(book.upsert(update).unwrap());
        assert_eq!(book.rooms.len(), MAX_ROOMS);
        assert_eq!(book.priorities.len(), MAX_ROOMS);
        for invalid in [
            BudgetContext {
                full_outbound_target: 0,
                ..context()
            },
            BudgetContext {
                told: false,
                on_screen: Some(room(0)),
                ..context()
            },
            BudgetContext {
                on_screen: Some(room(MAX_ROOMS as u32)),
                ..context()
            },
        ] {
            assert!(matches!(
                book.plan(invalid),
                Err(BudgetError::InvalidContext)
            ));
        }
    }
}
