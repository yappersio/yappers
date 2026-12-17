//! Event-driven, account-private wake hints and Space read sync between own devices. Loss of
//! a hint never loses a message; a read record a sibling missed is folded from the account core
//! when it next syncs.
use crate::HubApp;
use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    sibling_wake::{SiblingWakeState, WakeChannel},
    space_wake::SpaceWakeLevel,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

mod mentions;
mod runtime;
pub use mentions::mentions_name;
#[cfg(test)]
mod tests;
pub(crate) use runtime::SiblingWakeRuntime;
pub const SIBLING_WAKE_DELAY: Duration = Duration::from_secs(10);
const MAX_PENDING: usize = 4096;
const RECENT_SIBLING_ACTIVITY: Duration = Duration::from_secs(30);
/// How soon a due decision is retried when the session query could not answer.
const SESSION_RETRY: Duration = Duration::from_secs(1);
/// A wake this late no longer helps; the message still syncs.
const MAX_CANDIDATE_AGE: Duration = Duration::from_secs(60);
/// At most one signed read chunk per device this often; moves in between merge into the next.
const READ_SPACING: Duration = Duration::from_secs(2);
/// Quiet after the last Space message a push catch-up admitted: its local notice is out.
const CATCHUP_SETTLE: Duration = Duration::from_secs(1);
type Message = (RoomId, RoomChannelId, RoomOperationId);
type Device = (DeviceId, u32);

/// One stored registration change, applied to a loaded room index in place.
#[derive(Clone, Debug)]
pub(crate) enum SpaceWakeRegistrationChange {
    /// A row was stored or replaced for one member device.
    Set(Box<hub_store::SpaceWakeWakerRegistration>),
    /// A row was cleared for one member device.
    Clear {
        room: RoomId,
        account: AccountId,
        device: DeviceId,
    },
}

impl SpaceWakeRegistrationChange {
    pub(crate) fn room(&self) -> RoomId {
        match self {
            Self::Set(row) => row.room,
            Self::Clear { room, .. } => *room,
        }
    }
}

const MAX_SPACE_WAKE_REGISTRATION_CHANGES: usize = 4_096;

/// Full device-local policy. The signed sibling frame is a bounded projection.
#[derive(PartialEq, Eq)]
struct LocalSpaceWakePolicy {
    enabled: bool,
    all_spaces: BTreeSet<RoomId>,
    unresolved: BTreeSet<RoomId>,
    muted_spaces: BTreeSet<RoomId>,
    channels: BTreeMap<RoomId, BTreeMap<RoomChannelId, bool>>,
}

impl LocalSpaceWakePolicy {
    // Only channels from a still-selected, unresolved All room may carry
    // forward. Current explicit choices (especially mutes) always win.
    fn retain_expansion(&self, next: &mut SiblingWakeState, previous: &SiblingWakeState) {
        use hub_core::sibling_wake::MAX_WAKE_CHANNELS;
        if self.unresolved.is_empty() || !next.enabled {
            return;
        }
        let mut choices: BTreeMap<_, _> = next
            .channels
            .as_slice()
            .iter()
            .cloned()
            .map(|choice| ((choice.room, choice.channel), choice))
            .collect();
        for channel in previous.channels.as_slice() {
            if choices.len() == MAX_WAKE_CHANNELS {
                break;
            }
            if channel.all && self.unresolved.contains(&channel.room) {
                choices
                    .entry((channel.room, channel.channel))
                    .or_insert_with(|| channel.clone());
            }
        }
        next.channels = hub_core::bounded::BoundedVec::new(choices.into_values().collect())
            .expect("bounded expansion");
    }

    fn new(
        enabled: bool,
        all_spaces: impl IntoIterator<Item = RoomId>,
        muted_spaces: impl IntoIterator<Item = RoomId>,
        channels: impl IntoIterator<Item = WakeChannel>,
    ) -> Self {
        let mut by_room = BTreeMap::<_, BTreeMap<_, _>>::new();
        for channel in channels {
            by_room
                .entry(channel.room)
                .or_default()
                .entry(channel.channel)
                .and_modify(|all| *all &= channel.all)
                .or_insert(channel.all);
        }
        Self {
            enabled,
            all_spaces: all_spaces.into_iter().collect(),
            unresolved: BTreeSet::new(),
            muted_spaces: muted_spaces.into_iter().collect(),
            channels: by_room,
        }
    }
}

#[derive(Default)]
pub(crate) struct WakeState {
    local: Mutex<Option<(AccountId, SiblingWakeState)>>,
    local_space_policy: Mutex<Option<(AccountId, LocalSpaceWakePolicy)>>,
    pub(crate) reads_dirty: std::sync::atomic::AtomicBool,
    /// Whether the account's manifest lists another active device: the gate for signing read
    /// records, which every sibling adopts whatever its wake interests.
    siblings: std::sync::atomic::AtomicBool,
    /// Whether another active device of this account declared enabled interests. Without
    /// one, admission and read hooks do no wake work at all.
    sibling_interests: std::sync::atomic::AtomicBool,
    /// Per admitted message: when it arrived (monotonic and wall clock) and when it was written.
    #[expect(
        clippy::type_complexity,
        reason = "Each account/message budget retains its monotonic window, epoch and admitted count."
    )]
    admitted: Mutex<BTreeMap<(AccountId, Message), (Instant, u64, u64)>>,
    pub(crate) changed: Notify,
    pub(crate) catchup: Notify,
    /// Bumped per admitted batch holding another account's channel message, after its
    /// invalidations went out; a woken device's catch-up progress.
    space_progress: std::sync::atomic::AtomicU64,
    progressed: Notify,
    /// Whether this device is an active Space waker with registrations: the
    /// cheap gate for the per-message admission hook (#170).
    space_wake_wanted: std::sync::atomic::AtomicBool,
    /// Per newly admitted Space message: when it arrived and when it was
    /// written, until the waker's due pass takes it.
    space_admitted: Mutex<BTreeMap<Message, (Instant, u64)>>,
    /// Rooms whose stored registrations changed since the waker's last pass;
    /// their in-memory indexes are dropped when a burst overflowed the change
    /// queue.
    space_wake_registration_rooms: Mutex<BTreeSet<RoomId>>,
    /// Registration rows stored or cleared since the waker's last pass; a
    /// loaded room index applies them instead of rebuilding.
    space_wake_registration_changes: Mutex<Vec<SpaceWakeRegistrationChange>>,
    /// Wakes the waker runtime on a registration, consent or admission change.
    pub(crate) space_wake_changed: Notify,
    /// A validated remote waker change only affects its own Space.
    member_waker_rooms: Mutex<BTreeSet<RoomId>>,
    pub(crate) member_waker_changed: Notify,
    pub(crate) member_policy_changed: Notify,
    /// Conversations a sibling device read, for the host to dismiss their notices here.
    reads_elsewhere:
        std::sync::OnceLock<tokio::sync::broadcast::Sender<(AccountId, ReadElsewhere)>>,
}

/// How many reads-elsewhere events a slow host may fall behind before it skips some.
const READS_ELSEWHERE_BACKLOG: usize = 256;

/// A conversation another device of the account read, moving this device's read state with it
/// (owner decision 2026-11-21): the host dismisses its notices here, as a local read does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadElsewhere {
    Direct {
        peer_account_id: AccountId,
    },
    Channel {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
}
impl WakeState {
    pub(crate) fn admitted(&self, account: AccountId, message: Message, created_at_ms: u64) {
        let mut queued = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if queued.len() < MAX_PENDING {
            queued.entry((account, message)).or_insert_with(|| {
                (
                    Instant::now(),
                    crate::push_registration::transport::wall_ms(),
                    created_at_ms,
                )
            });
        }
        self.changed.notify_one();
    }
    pub(crate) fn read_changed(&self) {
        self.reads_dirty
            .store(true, std::sync::atomic::Ordering::Release);
        if self.siblings() {
            self.changed.notify_one();
        }
    }
    /// Cheap gate for read hooks; the runtime keeps it current.
    pub(crate) fn siblings(&self) -> bool {
        self.siblings.load(std::sync::atomic::Ordering::Acquire)
    }
    fn set_siblings(&self, any: bool) {
        self.siblings
            .store(any, std::sync::atomic::Ordering::Release);
    }
    /// Queues one newly admitted Space message for the waker's due pass.
    pub(crate) fn space_wake_admitted(&self, message: Message, created_at_ms: u64) {
        let mut queued = self
            .space_admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if queued.len() < MAX_PENDING {
            queued
                .entry(message)
                .or_insert_with(|| (Instant::now(), created_at_ms));
        }
        drop(queued);
        self.space_wake_changed.notify_one();
    }
    /// Takes every queued Space message, leaving the map empty.
    pub(crate) fn take_space_admitted(&self) -> BTreeMap<Message, (Instant, u64)> {
        std::mem::take(
            &mut *self
                .space_admitted
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
    /// A room's stored registrations changed: a loaded index applies the one
    /// row. A queue overflow falls back to dropping the rooms' indexes.
    pub(crate) fn space_wake_registration_changed(&self, change: SpaceWakeRegistrationChange) {
        let mut changes = self
            .space_wake_registration_changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if changes.len() >= MAX_SPACE_WAKE_REGISTRATION_CHANGES {
            let mut rooms = self
                .space_wake_registration_rooms
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            rooms.extend(changes.iter().map(SpaceWakeRegistrationChange::room));
            changes.clear();
        }
        changes.push(change);
        drop(changes);
        self.space_wake_changed.notify_one();
    }
    /// A registration changed without a usable row to apply: drop the room's
    /// loaded index so the next message rebuilds it from the store.
    pub(crate) fn space_wake_registration_rebuild(&self, room_id: RoomId) {
        self.space_wake_registration_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(room_id);
        self.space_wake_changed.notify_one();
    }
    /// Takes every room whose registration index must be dropped because a
    /// burst overflowed the change queue.
    pub(crate) fn take_space_wake_registration_rooms(&self) -> BTreeSet<RoomId> {
        std::mem::take(
            &mut *self
                .space_wake_registration_rooms
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
    /// Takes every stored registration change since the last pass.
    pub(crate) fn take_space_wake_registration_changes(&self) -> Vec<SpaceWakeRegistrationChange> {
        std::mem::take(
            &mut *self
                .space_wake_registration_changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
    /// Cheap gate for the per-message admission hook; the waker runtime keeps
    /// it current.
    pub(crate) fn space_wake_wanted(&self) -> bool {
        self.space_wake_wanted
            .load(std::sync::atomic::Ordering::Acquire)
    }
    pub(crate) fn set_space_wake_wanted(&self, wanted: bool) {
        self.space_wake_wanted
            .store(wanted, std::sync::atomic::Ordering::Release);
    }
    #[cfg(test)]
    pub(crate) fn queued_hints(&self) -> usize {
        self.admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
    /// Cheap gate for per-message hooks; the runtime keeps it current.
    pub(crate) fn sibling_interests(&self) -> bool {
        self.sibling_interests
            .load(std::sync::atomic::Ordering::Acquire)
    }
    fn set_sibling_interests(&self, declared: bool) {
        self.sibling_interests
            .store(declared, std::sync::atomic::Ordering::Release);
    }
    pub(crate) fn space_progressed(&self) {
        self.space_progress
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.progressed.notify_waiters();
    }
    pub(crate) fn space_progress(&self) -> u64 {
        self.space_progress
            .load(std::sync::atomic::Ordering::Acquire)
    }
    /// Waits for a push wake's Space catch-up, from progress count `since`: until no Space
    /// message has landed for [`CATCHUP_SETTLE`] after the last one (or after a mailbox fetch
    /// that brought items), and never past `deadline`. With no progress at all it waits for
    /// `deadline`: nothing tells that peers had nothing new.
    pub(crate) async fn settle_catchup(&self, since: u64, fetched: bool, deadline: Instant) {
        let mut seen = since;
        let mut quiet_from = fetched.then(Instant::now);
        loop {
            let progressed = self.progressed.notified();
            tokio::pin!(progressed);
            progressed.as_mut().enable();
            let count = self.space_progress();
            if count != seen {
                seen = count;
                quiet_from = Some(Instant::now());
            }
            let until = quiet_from.map_or(deadline, |at| (at + CATCHUP_SETTLE).min(deadline));
            tokio::select! {
                biased;
                () = tokio::time::sleep_until(until) => return,
                () = &mut progressed => {}
            }
        }
    }
    fn reads_elsewhere(&self) -> &tokio::sync::broadcast::Sender<(AccountId, ReadElsewhere)> {
        self.reads_elsewhere
            .get_or_init(|| tokio::sync::broadcast::channel(READS_ELSEWHERE_BACKLOG).0)
    }
    pub(crate) fn local(&self, account: AccountId) -> Option<SiblingWakeState> {
        self.local
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|(owner, _)| *owner == account)
            .map(|(_, state)| state)
    }

    pub(crate) fn member_waker_changed(&self, room: RoomId) {
        if self
            .member_waker_rooms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(room)
        {
            self.member_waker_changed.notify_one();
        }
    }

    pub(crate) fn take_member_waker_rooms(&self) -> BTreeSet<RoomId> {
        std::mem::take(
            &mut *self
                .member_waker_rooms
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    pub(crate) fn local_space_settings(
        &self,
        account: AccountId,
        room: RoomId,
    ) -> Option<crate::push_registration::SpaceWakeSettings> {
        use crate::push_registration::SpaceWakeSettings;

        let held = self
            .local_space_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (_, policy) = held.as_ref().filter(|(owner, _)| *owner == account)?;
        if !policy.enabled || policy.muted_spaces.contains(&room) {
            return Some(SpaceWakeSettings::disabled());
        }
        let all_messages = policy.all_spaces.contains(&room);
        Some(SpaceWakeSettings {
            enabled: true,
            level: if all_messages {
                SpaceWakeLevel::ALL
            } else {
                SpaceWakeLevel::MENTIONS
            },
            channels: policy
                .channels
                .get(&room)
                .into_iter()
                .flatten()
                .filter(|(_, all)| !all_messages || !**all)
                .map(|(&channel, &all)| hub_store::SpaceWakeChannelChoice { channel, all })
                .collect(),
        })
    }
}
impl HubApp {
    /// Conversations another device of the account read from now on: the host dismisses their
    /// notices on this device. A host that falls behind skips the oldest (`Lagged`).
    pub fn subscribe_reads_elsewhere(
        &self,
    ) -> tokio::sync::broadcast::Receiver<(AccountId, ReadElsewhere)> {
        self.sibling_wake.reads_elsewhere().subscribe()
    }

    /// Tells the host that a sibling's read moved `read`'s read state here.
    pub(crate) fn read_elsewhere(&self, account: AccountId, read: ReadElsewhere) {
        let _ = self.sibling_wake.reads_elsewhere().send((account, read));
    }

    /// Expand All-message Spaces from native metadata, independent of WebView query caches.
    /// `channels` holds only explicit choices. Keep the complete local policy
    /// while publishing the subset the sibling frame can express safely.
    pub fn set_sibling_wake_space_interests(
        self: &std::sync::Arc<Self>,
        account: AccountId,
        enabled: bool,
        all_spaces: Vec<RoomId>,
        channels: Vec<WakeChannel>,
        muted: Vec<RoomId>,
    ) -> Result<(), &'static str> {
        self.set_sibling_wake_space_interests_with(
            account,
            enabled,
            all_spaces,
            channels,
            muted,
            |room| self.scoped_rooms().space_wake_channels(account, room),
        )
    }

    fn set_sibling_wake_space_interests_with(
        &self,
        account: AccountId,
        enabled: bool,
        all_spaces: Vec<RoomId>,
        channels: Vec<WakeChannel>,
        muted: Vec<RoomId>,
        lookup: impl Fn(RoomId) -> Result<Vec<RoomChannelId>, ()>,
    ) -> Result<(), &'static str> {
        use hub_core::sibling_wake::{MAX_WAKE_CHANNELS, MAX_WAKE_MUTED_SPACES};
        self.validate_wake_account(account)?;
        let mut policy = LocalSpaceWakePolicy::new(enabled, all_spaces, muted, channels);
        let mut selected = BTreeMap::new();
        let mut omitted_all = false;
        let mut omitted_mute = policy.muted_spaces.len() > MAX_WAKE_MUTED_SPACES;
        let mut select = |channel: WakeChannel| {
            let key = (channel.room, channel.channel);
            if policy.muted_spaces.contains(&channel.room) || selected.contains_key(&key) {
                return true;
            }
            if selected.len() < MAX_WAKE_CHANNELS {
                selected.insert(key, channel);
                return true;
            }
            false
        };
        for all in [false, true] {
            for (&room, channels) in &policy.channels {
                for (&channel, &choice) in channels {
                    if all == choice && !select(WakeChannel { room, channel, all }) {
                        omitted_all |= all;
                        omitted_mute |= !all;
                    }
                }
            }
        }
        'expand: for &room in &policy.all_spaces {
            if !enabled || policy.muted_spaces.contains(&room) {
                continue;
            }
            let expanded = match lookup(room) {
                Ok(channels) => channels,
                Err(()) => {
                    policy.unresolved.insert(room);
                    continue;
                }
            };
            for channel in expanded {
                if !select(WakeChannel {
                    room,
                    channel,
                    all: true,
                }) {
                    omitted_all = true;
                    break 'expand;
                }
            }
        }
        // A missing mute authorizes mentions in the existing sibling frame.
        // The device-wide disable is its only safe projection in that case.
        let next = sibling_wake_state(
            enabled && !omitted_mute,
            selected.into_values().collect(),
            policy
                .muted_spaces
                .iter()
                .copied()
                .take(MAX_WAKE_MUTED_SPACES)
                .collect(),
        )?;
        let unresolved_rooms = policy.unresolved.len();
        let changed = self.publish_local_wake_policy(account, next, policy)?;
        if changed && enabled && (omitted_mute || omitted_all) {
            tracing::warn!(
                suppressed = omitted_mute,
                "sibling wake interests pending because the current frame is full"
            );
        }
        // The local policy was accepted. Pending channel expansion must not
        // prevent iOS from applying the device's notification permission.
        if changed && unresolved_rooms != 0 {
            tracing::debug!(unresolved_rooms, "All Space channel expansion pending");
        }
        Ok(())
    }

    /// Device-local notification policy, mirrored only into this account's signed core.
    /// Reject overflow atomically: never silently discard a mute.
    pub fn set_sibling_wake_interests(
        &self,
        account: AccountId,
        enabled: bool,
        mut channels: Vec<WakeChannel>,
        mut muted_spaces: Vec<RoomId>,
    ) -> Result<(), &'static str> {
        self.validate_wake_account(account)?;
        channels.sort_by_key(|c| (c.room, c.channel));
        muted_spaces.sort();
        muted_spaces.dedup();
        let next = sibling_wake_state(enabled, channels, muted_spaces)?;
        let policy = LocalSpaceWakePolicy::new(
            enabled,
            [],
            next.muted_spaces.as_slice().iter().copied(),
            next.channels.as_slice().iter().cloned(),
        );
        self.publish_local_wake_policy(account, next, policy)?;
        Ok(())
    }

    fn validate_wake_account(&self, account: AccountId) -> Result<(), &'static str> {
        if self
            .store()
            .local_identity()
            .map_err(|_| "wake_identity_unavailable")?
            .is_none_or(|id| id.account_id() != account)
        {
            return Err("wake_account_mismatch");
        }
        Ok(())
    }

    fn publish_local_wake_policy(
        &self,
        account: AccountId,
        mut sibling: SiblingWakeState,
        space: LocalSpaceWakePolicy,
    ) -> Result<bool, &'static str> {
        let (sibling_changed, space_changed) = {
            let book = &self.sibling_wake;
            let mut local = book.local.lock().unwrap_or_else(PoisonError::into_inner);
            let mut policy = book
                .local_space_policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.validate_wake_account(account)?;
            if let Some((_, previous)) = local.as_ref().filter(|(owner, _)| *owner == account) {
                space.retain_expansion(&mut sibling, previous);
            }
            let sibling = Some((account, sibling));
            let space = Some((account, space));
            let changed = (*local != sibling, *policy != space);
            *local = sibling;
            *policy = space;
            changed
        };
        if sibling_changed {
            self.sibling_wake.changed.notify_one();
        }
        if space_changed {
            self.sibling_wake.member_policy_changed.notify_one();
        }
        Ok(sibling_changed || space_changed)
    }
}

fn sibling_wake_state(
    enabled: bool,
    channels: Vec<WakeChannel>,
    muted_spaces: Vec<RoomId>,
) -> Result<SiblingWakeState, &'static str> {
    use hub_core::{bounded::BoundedVec, codec::CanonicalBody, wire::WireVersion};

    let state = SiblingWakeState {
        version: WireVersion::new(),
        enabled,
        channels: BoundedVec::new(channels).map_err(|_| "wake_interest_capacity")?,
        muted_spaces: BoundedVec::new(muted_spaces).map_err(|_| "wake_interest_capacity")?,
        ext: Default::default(),
    };
    state
        .validate_shape()
        .map_err(|_| "wake_interest_invalid")?;
    Ok(state)
}

#[derive(Clone, Copy)]
struct Candidate {
    message: Message,
    created_at_ms: u64,
    arrived: Instant,
    arrived_ms: u64,
    due: Instant,
}
#[derive(Default)]
struct Pending(BTreeMap<(Device, Message), Candidate>);
impl Pending {
    fn insert(
        &mut self,
        device: Device,
        message: Message,
        created_at_ms: u64,
        (arrived, arrived_ms): (Instant, u64),
    ) {
        if self.0.len() < MAX_PENDING {
            self.0.entry((device, message)).or_insert(Candidate {
                message,
                created_at_ms,
                arrived,
                arrived_ms,
                due: arrived + SIBLING_WAKE_DELAY,
            });
        }
    }
    fn deadline(&self) -> Option<Instant> {
        self.0.values().map(|c| c.due).min()
    }
    /// Take only the candidates whose own deadline passed; later arrivals stay pending.
    fn due(&mut self, now: Instant) -> BTreeMap<Device, Vec<Candidate>> {
        let mut due = BTreeMap::<_, Vec<_>>::new();
        self.0.retain(|(device, _), c| {
            if c.due <= now {
                due.entry(*device).or_default().push(*c);
                false
            } else {
                true
            }
        });
        due
    }
    /// Keep a taken candidate for a later decision.
    fn postpone(&mut self, device: Device, candidate: Candidate, due: Instant) {
        self.0
            .entry((device, candidate.message))
            .or_insert(Candidate { due, ..candidate });
    }
    /// A sent wake makes the device sync everything that arrived before it.
    fn woke(&mut self, device: Device, sent: Instant) {
        self.0
            .retain(|(target, _), c| *target != device || c.arrived > sent);
    }
}
/// What a due candidate's target is doing, decided only when the candidate is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    /// Live, or in touch after the message arrived: it holds the message itself.
    Live,
    /// Decide again after this long.
    Retry(Duration),
    Asleep,
}
/// Liveness is an active sibling session or a successful contact within
/// [`RECENT_SIBLING_ACTIVITY`], never Space presence. `session` is `None` when the bounded
/// session query did not answer; `contact_at` is the target's last successful contact with
/// this device. A contact from before the message holds the wake back for at most that window.
fn liveness(
    session: Option<bool>,
    contact_at: Option<u64>,
    arrived_ms: u64,
    now_ms: u64,
) -> Liveness {
    let recent = RECENT_SIBLING_ACTIVITY.as_millis() as u64;
    match (session, contact_at) {
        (Some(true), _) => Liveness::Live,
        (_, Some(at)) if at >= arrived_ms => Liveness::Live,
        (_, Some(at)) if now_ms.saturating_sub(at) < recent => {
            Liveness::Retry(Duration::from_millis(recent - now_ms.saturating_sub(at)))
        }
        (None, _) => Liveness::Retry(SESSION_RETRY),
        (Some(false), _) => Liveness::Asleep,
    }
}
/// Coalesces read publication: one signed chunk per [`READ_SPACING`], so a burst of reads
/// signs one record and an offline sibling catching up folds only each channel's newest. Every chunk reads the
/// newest durable position per channel, so moves in between merge and the newest wins.
#[derive(Default)]
struct ReadPublication {
    next: Option<Instant>,
}
impl ReadPublication {
    /// `Ok` with the next chunk's earliest time when one may be signed now, else `Err` with
    /// the time it may.
    fn take(&mut self, now: Instant) -> Result<Instant, Instant> {
        match self.next {
            Some(at) if now < at => Err(at),
            _ => {
                let next = now + READ_SPACING;
                self.next = Some(next);
                Ok(next)
            }
        }
    }
}
/// Signed selectors are sorted and unique (`validate_shape`), so lookups are binary searches.
fn channel_choice(state: &SiblingWakeState, message: Message) -> Option<&WakeChannel> {
    let channels = state.channels.as_slice();
    channels
        .binary_search_by_key(&(message.0, message.1), |c| (c.room, c.channel))
        .ok()
        .map(|at| &channels[at])
}
/// The checks that need no decrypt: whether `state` could want `message` at all.
fn could_match(state: &SiblingWakeState, message: Message) -> bool {
    state.enabled
        && state
            .muted_spaces
            .as_slice()
            .binary_search(&message.0)
            .is_err()
        && channel_choice(state, message).is_none_or(|channel| channel.all)
}
fn matches(state: &SiblingWakeState, message: Message, mention: bool) -> bool {
    could_match(state, message)
        && channel_choice(state, message).map_or(mention, |channel| channel.all)
}
pub(crate) type ReadPositions = BTreeMap<(RoomId, RoomChannelId), (u64, RoomOperationId)>;
pub(crate) fn observed_reads(
    operations: &[hub_viewbase::domain::DecodedDomainOperation],
) -> ReadPositions {
    let mut positions = ReadPositions::new();
    for op in operations {
        let hub_viewbase::domain::DecodedDomainBody::SiblingWakeReads(update) = op.body() else {
            continue;
        };
        merge_reads(&mut positions, update);
    }
    positions
}
/// `update`'s positions, as one record the DM history row or the mailbox carries them.
pub(crate) fn read_positions(update: &hub_core::sibling_wake::SiblingWakeReads) -> ReadPositions {
    let mut positions = ReadPositions::new();
    merge_reads(&mut positions, update);
    positions
}
/// Folds `update` into `positions`, keeping the newest per channel.
fn merge_reads(positions: &mut ReadPositions, update: &hub_core::sibling_wake::SiblingWakeReads) {
    for read in update.reads.as_slice() {
        let position = (read.created_at_ms, read.operation);
        positions
            .entry((read.room, read.channel))
            .and_modify(|old| *old = (*old).max(position))
            .or_insert(position);
    }
}
fn read(positions: &ReadPositions, candidate: &Candidate) -> bool {
    positions
        .get(&(candidate.message.0, candidate.message.1))
        .is_some_and(|position| *position >= (candidate.created_at_ms, candidate.message.2))
}

#[cfg(feature = "swarm-hooks")]
impl HubApp {
    /// Whether the running owner observed another active device's signed wake interests.
    pub fn swarm_sibling_wake_ready(&self) -> bool {
        self.sibling_wake.sibling_interests()
    }
}
