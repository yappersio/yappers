//! Plan slice S45b (ADR 0055 owner decisions 82 and 83): who is typing in
//! which text channel. Typing signals are ephemeral: every one lives in this
//! app's memory ([`ScopedTyping`], held by the registry) for seconds, and
//! nothing of them is ever stored.
//!
//! ## This device's signals
//!
//! While its user types in a text channel it may write in
//! ([`ScopedRoomUseCases::set_typing`]), a device sends a typing signal
//! signed by the device key its sessions run with to every session whose
//! peer views the channel and may read it (P-PRESENCE-SCALE D2,
//! `super::viewing`), at most once per [`TYPING_REPEAT_DUE_MS`] (4 s)
//! -- its callers ask every [`TYPING_REPEAT_MS`] (5 s) -- and a `STOPPED`
//! one when the user sends or clears the draft. Each signal is created after
//! the device's last one. With the typing-indicator setting off (owner
//! decision 83, [`ScopedRoomUseCases::set_typing_indicators`]), it neither
//! sends nor shows anything: the setting is reciprocal.
//!
//! ## The book
//!
//! Each text channel holds at most [`TYPING_MAX_HELD_PER_CHANNEL`] (32)
//! typers, one entry per account: shown for [`TYPING_DISPLAY_MS`] (8 s)
//! after its last signal's receipt, or until its device's `STOPPED` signal.
//! A new typer past the cap is dropped, and not forwarded. Every change of a
//! channel's typers goes to [`ScopedRoomUseCases::subscribe_typing`]'s
//! subscribers, the local account left out, and only a change: a typer's
//! repeated signal that leaves the list as it was sends nothing. A
//! subscriber keeps each channel's list until the next change for it; the
//! book itself ends a typer and sends that change. The Space's presence task
//! (`super::space_presence`) sweeps the book at its soonest deadline and,
//! whenever the Space admits a Space or channel-authority operation, drops
//! every typer whose standing is gone; the book of a Space goes with that
//! task.
//!
//! ## Receiving
//!
//! A `Typing` frame (29) from a peer that may not read its channel, of
//! another Space, or of this device itself is dropped. Every other signal is
//! validated before anything uses or forwards it, cheapest first: this
//! device reads the channel; the signal is fresh -- at most
//! [`hub_core::limits::TYPING_MAX_AGE_MS`] (30 s) old or the allowed skew
//! ahead; it was created strictly after the watermark this device holds for
//! its device in the channel, which stays until 30 s past the later of the
//! signal's creation and its receipt, so no replay is taken; a typing signal
//! comes at least [`TYPING_MIN_ACCEPT_INTERVAL_MS`] (2.5 s) after its
//! account's last accepted one in the Space, and a `STOPPED` one only as the
//! successor of a typing signal taken from its device in the channel; it is
//! signed by an active device of the author's current manifest; and its
//! author may write in the text channel
//! (`hub_room::GovernanceState::typing_standing`). A valid typing signal is
//! held and forwarded to every session of every other peer that views the
//! channel and may read it, on the writer queue's droppable live class; a
//! `STOPPED` one is forwarded only when it ended a typer here. A device that
//! views nothing in a Space so receives no typing from it. A dropped signal is never
//! forwarded, so the rate limit caps flooding across the whole Space, and a
//! device's `STOPPED` signals never outnumber its typing ones.
//!
//! ## Blocks
//!
//! Plan slice S40: an account the local account blocked (`super::blocks`) is
//! never shown typing -- every list above leaves it out, as it leaves out the
//! local account -- but its signals are held and forwarded like any other's:
//! a block is local, and the channel's other readers still see it type. A
//! block that lands shows in each channel's next change.

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    limits::{
        TYPING_DISPLAY_MS, TYPING_MAX_AGE_MS, TYPING_MAX_HELD_PER_CHANNEL,
        TYPING_MIN_ACCEPT_INTERVAL_MS, TYPING_REPEAT_MS,
    },
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    typing_signal::{SignedTypingSignal, TypingFlags, TypingSignalUnsigned},
    wire::WireVersion,
};
use tokio::sync::broadcast;

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, blocks, gossip, governance,
    voice_presence::presence_now_ms,
};

/// How many typing changes a subscriber may fall behind by before
/// [`broadcast::error::RecvError::Lagged`]; one that lags reads
/// [`ScopedRoomUseCases::typing_snapshot`] instead.
const TYPING_CHANGES_CAPACITY: usize = 256;

/// When this device's typing repeats after its last signal: a second before
/// [`TYPING_REPEAT_MS`], so a caller asking on input every 5 s (the
/// contract) is never refused by a clock read late behind a lock or a
/// timer, and its peers, which show a typer for [`TYPING_DISPLAY_MS`] (8 s)
/// after its last signal, never see it flicker.
pub(super) const TYPING_REPEAT_DUE_MS: u64 = TYPING_REPEAT_MS - 1_000;

/// Where a member types: a text channel's main timeline, or one of its
/// threads (docs/design/threads.md) by the thread id its messages name.
pub(super) type TypingPlace = (RoomChannelId, Option<RoomOperationId>);

/// One text channel's or thread's typers changed: every account typing there
/// now, the local account left out, the most recent first. `thread` is the
/// thread id, `None` for the channel itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedTypingChange {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub thread: Option<RoomOperationId>,
    pub account_ids: Vec<AccountId>,
}

/// This app's typing book (see the module doc).
pub(super) struct ScopedTyping {
    state: Mutex<TypingBook>,
    changes: broadcast::Sender<ScopedTypingChange>,
}

impl Default for ScopedTyping {
    fn default() -> Self {
        Self {
            state: Mutex::new(TypingBook {
                enabled: true,
                rooms: BTreeMap::new(),
                last_created_ms: 0,
            }),
            changes: broadcast::channel(TYPING_CHANGES_CAPACITY).0,
        }
    }
}

struct TypingBook {
    /// The typing-indicator setting (owner decision 83).
    enabled: bool,
    rooms: BTreeMap<RoomId, RoomTyping>,
    /// The creation time of this device's last signal.
    last_created_ms: u64,
}

/// One Space's typers, watermarks and rates, and this device's own signals
/// there.
#[derive(Default)]
struct RoomTyping {
    /// Each text channel's and thread's typers, by account.
    channels: BTreeMap<TypingPlace, BTreeMap<AccountId, Typer>>,
    /// The creation time of the last signal taken from each device in each
    /// channel, and until when it is kept.
    watermarks: BTreeMap<(RoomChannelId, AccountId, DeviceId), Watermark>,
    /// When each account's last signal that was not `STOPPED` was taken.
    accepted: BTreeMap<AccountId, u64>,
    /// This device's last signal in each channel and thread.
    local: BTreeMap<TypingPlace, LocalTyping>,
}

/// One account typing in a channel.
#[derive(Clone, Copy)]
struct Typer {
    /// The device its last signal came from.
    device_id: DeviceId,
    /// When that signal was received.
    received_ms: u64,
}

impl Typer {
    fn expires_at_ms(self) -> u64 {
        self.received_ms.saturating_add(TYPING_DISPLAY_MS)
    }
}

/// The last signal taken from a device in a channel.
#[derive(Clone, Copy)]
struct Watermark {
    created_at_ms: u64,
    keep_until_ms: u64,
    /// Whether it was `STOPPED`: the device's next `STOPPED` signal then has
    /// no typing signal to succeed.
    stopped: bool,
}

/// What taking one admitted signal did.
#[derive(Clone)]
struct Taken {
    /// The places whose typers changed.
    changed: Vec<TypingPlace>,
    /// Whether it goes on to the channel's other readers: a typing signal
    /// always, a `STOPPED` one only when it ended a typer.
    forward: bool,
}

/// `typers`' accounts, the most recent first.
fn most_recent_first(typers: &BTreeMap<AccountId, Typer>) -> Vec<AccountId> {
    let mut order: Vec<(AccountId, Typer)> = typers
        .iter()
        .map(|(account_id, typer)| (*account_id, *typer))
        .collect();
    order.sort_by_key(|(account_id, typer)| (Reverse(typer.received_ms), *account_id));
    order
        .into_iter()
        .map(|(account_id, _)| account_id)
        .collect()
}

/// `typers` as this device shows them: without the accounts of `blocked`,
/// which the local account blocked (plan slice S40).
fn shown(
    mut typers: Vec<AccountId>,
    blocked: &crate::scoped_room::blocks::BlockedAccounts,
) -> Vec<AccountId> {
    typers.retain(|account_id| !blocked.contains(account_id));
    typers
}

/// This device's last signal in a channel.
#[derive(Clone, Copy)]
struct LocalTyping {
    created_at_ms: u64,
    stopped: bool,
}

impl RoomTyping {
    /// Whether `unsigned`, fresh and received at `now_ms`, passes the
    /// watermark, the rate and the cap (see the module doc's "Receiving").
    fn admits(&self, unsigned: &TypingSignalUnsigned, now_ms: u64) -> bool {
        let key = (unsigned.channel_id, unsigned.account_id, unsigned.device_id);
        let watermark = self.watermarks.get(&key);
        let above_watermark =
            watermark.is_none_or(|watermark| unsigned.created_at_ms > watermark.created_at_ms);
        if !above_watermark {
            return false;
        }
        if unsigned.flags.contains(TypingFlags::STOPPED) {
            // Only as the successor of a typing signal of its device.
            return watermark.is_some_and(|watermark| !watermark.stopped);
        }
        let too_soon = self
            .accepted
            .get(&unsigned.account_id)
            .is_some_and(|at| now_ms < at.saturating_add(TYPING_MIN_ACCEPT_INTERVAL_MS));
        let typers = self.channels.get(&place_of(unsigned));
        let full = typers.is_some_and(|typers| {
            typers.len() >= TYPING_MAX_HELD_PER_CHANNEL
                && !typers.contains_key(&unsigned.account_id)
        });
        !too_soon && !full
    }

    /// Takes `unsigned`, admitted, at `now_ms`: what that did.
    fn accept(&mut self, unsigned: &TypingSignalUnsigned, now_ms: u64) -> Taken {
        let key = (unsigned.channel_id, unsigned.account_id, unsigned.device_id);
        let stopped = unsigned.flags.contains(TypingFlags::STOPPED);
        self.watermarks.insert(
            key,
            Watermark {
                created_at_ms: unsigned.created_at_ms,
                keep_until_ms: unsigned
                    .created_at_ms
                    .max(now_ms)
                    .saturating_add(TYPING_MAX_AGE_MS),
                stopped,
            },
        );
        let place = place_of(unsigned);
        let mut changed = Vec::new();
        // An account types in one place of a channel at a time: a signal for
        // a thread ends its typing in the channel's other places.
        for (other, typers) in &mut self.channels {
            if other.0 == place.0
                && *other != place
                && typers
                    .get(&unsigned.account_id)
                    .is_some_and(|typer| typer.device_id == unsigned.device_id)
            {
                typers.remove(&unsigned.account_id);
                changed.push(*other);
            }
        }
        self.channels.retain(|_, typers| !typers.is_empty());
        let typers = self.channels.entry(place).or_default();
        let forward = if stopped {
            let of_device = typers
                .get(&unsigned.account_id)
                .is_some_and(|typer| typer.device_id == unsigned.device_id);
            let ended = of_device && typers.remove(&unsigned.account_id).is_some();
            if ended {
                changed.push(place);
            }
            ended || !changed.is_empty()
        } else {
            self.accepted.insert(unsigned.account_id, now_ms);
            let before = most_recent_first(typers);
            let typer = Typer {
                device_id: unsigned.device_id,
                received_ms: now_ms,
            };
            typers.insert(unsigned.account_id, typer);
            if most_recent_first(typers) != before {
                changed.push(place);
            }
            true
        };
        if typers.is_empty() {
            self.channels.remove(&place);
        }
        Taken { changed, forward }
    }

    /// Drops everything past its deadline at `now_ms`; returns the channels
    /// whose typers changed.
    fn sweep(&mut self, now_ms: u64) -> Vec<TypingPlace> {
        let mut changed = Vec::new();
        self.channels.retain(|place, typers| {
            let before = typers.len();
            typers.retain(|_, typer| now_ms < typer.expires_at_ms());
            if typers.len() != before {
                changed.push(*place);
            }
            !typers.is_empty()
        });
        self.watermarks
            .retain(|_, watermark| now_ms < watermark.keep_until_ms);
        self.accepted
            .retain(|_, at| now_ms < at.saturating_add(TYPING_MIN_ACCEPT_INTERVAL_MS));
        self.local
            .retain(|_, local| now_ms < local.created_at_ms.saturating_add(TYPING_MAX_AGE_MS));
        changed
    }

    /// `place`'s typers, `local_account_id` left out, the most recent
    /// first.
    fn typers(&self, place: TypingPlace, local_account_id: AccountId) -> Vec<AccountId> {
        let mut typers = self
            .channels
            .get(&place)
            .map(most_recent_first)
            .unwrap_or_default();
        typers.retain(|account_id| *account_id != local_account_id);
        typers
    }
}

impl ScopedTyping {
    fn state(&self) -> MutexGuard<'_, TypingBook> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the subscribers `room_id`'s `channels` changed, each with its
    /// typers now but those of `blocked`, while the setting is on.
    fn announce(
        &self,
        book: &TypingBook,
        room_id: RoomId,
        places: &[TypingPlace],
        local_account_id: AccountId,
        blocked: &crate::scoped_room::blocks::BlockedAccounts,
    ) {
        if !book.enabled {
            return;
        }
        for place in places {
            let account_ids = book
                .rooms
                .get(&room_id)
                .map(|room| shown(room.typers(*place, local_account_id), blocked))
                .unwrap_or_default();
            // No subscriber is as unexceptional as a change nobody shows.
            let _ = self.changes.send(ScopedTypingChange {
                room_id,
                channel_id: place.0,
                thread: place.1,
                account_ids,
            });
        }
    }

    /// Whether the book would take `unsigned`, fresh, at `now_ms`.
    fn wants(&self, room_id: RoomId, unsigned: &TypingSignalUnsigned, now_ms: u64) -> bool {
        let book = self.state();
        match book.rooms.get(&room_id) {
            Some(room) => room.admits(unsigned, now_ms),
            // A Space quiet long enough to hold nothing admits as an empty
            // one does: never a `STOPPED` signal.
            None => RoomTyping::default().admits(unsigned, now_ms),
        }
    }

    /// Takes `unsigned`, validated, at `now_ms` when the book still admits
    /// it, telling the subscribers when its channel's typers changed, those
    /// of `blocked` left out: `None` when refused, else whether it goes on to
    /// the channel's other readers.
    fn accept(
        &self,
        room_id: RoomId,
        unsigned: &TypingSignalUnsigned,
        now_ms: u64,
        local_account_id: AccountId,
        blocked: &crate::scoped_room::blocks::BlockedAccounts,
    ) -> Option<bool> {
        let mut book = self.state();
        let room = book.rooms.entry(room_id).or_default();
        if !room.admits(unsigned, now_ms) {
            return None;
        }
        let taken = room.accept(unsigned, now_ms);
        if !taken.changed.is_empty() {
            self.announce(&book, room_id, &taken.changed, local_account_id, blocked);
        }
        Some(taken.forward)
    }

    /// When `room_id`'s typers or watermarks next need sweeping.
    pub(super) fn next_due_ms(&self, room_id: RoomId) -> Option<u64> {
        let book = self.state();
        let room = book.rooms.get(&room_id)?;
        let expiries = room
            .channels
            .values()
            .flat_map(|typers| typers.values().map(|typer| typer.expires_at_ms()));
        let watermarks = room
            .watermarks
            .values()
            .map(|watermark| watermark.keep_until_ms);
        expiries.chain(watermarks).min()
    }

    /// Every channel of every Space holding typers now, each with its
    /// typers, the local account and `blocked` left out; nothing while the
    /// setting is off.
    fn snapshot(
        &self,
        local_account_id: AccountId,
        blocked: &crate::scoped_room::blocks::BlockedAccounts,
    ) -> Vec<ScopedTypingChange> {
        let book = self.state();
        if !book.enabled {
            return Vec::new();
        }
        book.rooms
            .iter()
            .flat_map(|(room_id, room)| {
                room.channels.keys().map(move |place| ScopedTypingChange {
                    room_id: *room_id,
                    channel_id: place.0,
                    thread: place.1,
                    account_ids: shown(room.typers(*place, local_account_id), blocked),
                })
            })
            .filter(|change| !change.account_ids.is_empty())
            .collect()
    }
}

/// Takes a `Typing` frame's `signal`, which `peer` sent in `room_id` on
/// `topic`, `readers` knowing who may read what and `local` being this
/// device: validated before anything uses it, held and forwarded when valid
/// (see the module doc's "Receiving").
pub(super) fn received(
    app: &Arc<HubApp>,
    room_id: RoomId,
    peer: AccountId,
    readers: &gossip::GossipReaders,
    local: (AccountId, DeviceId),
    topic: RoomScopeId,
    signal: SignedTypingSignal,
) {
    let unsigned = &signal.unsigned;
    if unsigned.room_id != room_id
        || (unsigned.account_id, unsigned.device_id) == local
        || !readers.reads(peer, &topic)
    {
        return;
    }
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    let Ok(state) = governance::state(app, room_id) else {
        return;
    };
    let typing = app.scoped_room_runtime.typing();
    if state.channel_access(local.0, unsigned.channel_id).is_none()
        || !unsigned.is_fresh_at(now_ms)
        || !typing.wants(room_id, unsigned, now_ms)
        || !signed_by_author(app, &signal)
        || !state.typing_standing(unsigned.account_id, unsigned.channel_id)
    {
        return;
    }
    let blocked = blocks::blocked_accounts(app);
    let Some(forward) = typing.accept(room_id, unsigned, now_ms, local.0, &blocked) else {
        return;
    };
    if forward {
        let viewing = app.scoped_room_runtime.viewing();
        let channel_id = unsigned.channel_id;
        let frame = typing_frame(topic, signal);
        for queue in viewing.viewer_queues(room_id, channel_id, &topic, Some(peer)) {
            if let Err(error) = queue.enqueue_live(frame.clone()) {
                tracing::debug!(?error, "scoped typing: a frame did not encode");
            }
        }
    }
    // A new deadline to wait for.
    app.scoped_room_runtime.space_presence().wake(room_id);
}

/// `room_id`'s typers and watermarks past their deadline at `now_ms` go.
pub(super) fn tick(app: &HubApp, room_id: RoomId, now_ms: u64) {
    let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let blocked = blocks::blocked_accounts(app);
    let typing = app.scoped_room_runtime.typing();
    let mut book = typing.state();
    let Some(room) = book.rooms.get_mut(&room_id) else {
        return;
    };
    let changed = room.sweep(now_ms);
    let empty = room.channels.is_empty()
        && room.watermarks.is_empty()
        && room.accepted.is_empty()
        && room.local.is_empty();
    typing.announce(&book, room_id, &changed, local_account_id, &blocked);
    if empty {
        book.rooms.remove(&room_id);
    }
}

/// Drops `room_id`'s typers, watermarks and this device's own signals --
/// every Space's when `None` -- as the Space's presence task ends (see
/// `super::space_presence`'s module doc); each channel that showed typers is
/// told it has none.
pub(super) fn drop_rooms(app: &HubApp, room_id: Option<RoomId>) {
    let local_account_id = app.scoped_room_runtime.local_account_id(app.store()).ok();
    let blocked = blocks::blocked_accounts(app);
    let typing = app.scoped_room_runtime.typing();
    let mut book = typing.state();
    let dropped: Vec<(RoomId, RoomTyping)> = match room_id {
        Some(room_id) => book
            .rooms
            .remove(&room_id)
            .map(|room| (room_id, room))
            .into_iter()
            .collect(),
        None => std::mem::take(&mut book.rooms).into_iter().collect(),
    };
    let Some(local_account_id) = local_account_id else {
        return;
    };
    for (room_id, room) in dropped {
        let places: Vec<TypingPlace> = room.channels.keys().copied().collect();
        typing.announce(&book, room_id, &places, local_account_id, &blocked);
    }
}

/// Drops at once every typer in `room_id` who may not write in its channel
/// any more -- a kick, ban, leave, revoke or role change took it -- and every
/// typer of a channel this device may not read any more.
pub(super) fn drop_lost_standing(app: &Arc<HubApp>, room_id: RoomId) {
    let Ok(local_account_id) = app.scoped_room_runtime.local_account_id(app.store()) else {
        return;
    };
    let typing = app.scoped_room_runtime.typing();
    let held: Vec<(TypingPlace, Vec<AccountId>)> = typing
        .state()
        .rooms
        .get(&room_id)
        .map(|room| {
            room.channels
                .iter()
                .map(|(place, typers)| (*place, typers.keys().copied().collect()))
                .collect()
        })
        .unwrap_or_default();
    let Ok(state) = governance::state(app, room_id) else {
        return;
    };
    let mut lost = Vec::new();
    for (place, accounts) in held {
        let channel_id = place.0;
        // A channel this device may not read any more shows nobody.
        let reads = state.channel_access(local_account_id, channel_id).is_some();
        lost.extend(
            accounts
                .into_iter()
                .filter(|account_id| !reads || !state.typing_standing(*account_id, channel_id))
                .map(|account_id| (place, account_id)),
        );
    }
    if lost.is_empty() {
        return;
    }
    let blocked = blocks::blocked_accounts(app);
    let mut book = typing.state();
    let Some(room) = book.rooms.get_mut(&room_id) else {
        return;
    };
    let mut changed = Vec::new();
    for (place, account_id) in lost {
        let Some(typers) = room.channels.get_mut(&place) else {
            continue;
        };
        if typers.remove(&account_id).is_some() && !changed.contains(&place) {
            changed.push(place);
        }
        if typers.is_empty() {
            room.channels.remove(&place);
        }
    }
    typing.announce(&book, room_id, &changed, local_account_id, &blocked);
}

impl ScopedRoomUseCases {
    /// This device types in `channel_id` of `room_id` or stops (plan slice
    /// S45b, ADR 0055 owner decision 82; see `typing`'s module doc): while
    /// `typing`, a signal at most once per [`TYPING_REPEAT_DUE_MS`], for a
    /// caller asking every [`TYPING_REPEAT_MS`]; when not, one `STOPPED`
    /// signal after a typing one. Each goes to every session whose
    /// peer views the channel and may read it, signed by the device key the
    /// sessions run with. Nothing while the typing-indicator setting is off, without a
    /// running network, or when the local account may not write in the text
    /// channel.
    pub fn set_typing(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        typing: bool,
    ) -> Result<(), ScopedRoomError> {
        self.set_thread_typing(room_id, channel_id, None, typing)
    }

    /// [`Self::set_typing`] in the thread `thread` names, or in the channel
    /// itself for `None` (docs/design/threads.md): the signal names the
    /// thread in its extension region.
    pub fn set_thread_typing(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread: Option<RoomOperationId>,
        typing: bool,
    ) -> Result<(), ScopedRoomError> {
        let place = (channel_id, thread);
        let runtime = &self.app.scoped_room_runtime;
        if !runtime.typing().state().enabled {
            return Ok(());
        }
        let Some((device, account_id)) = runtime.space_presence().local_device() else {
            return Ok(());
        };
        let state = governance::state(&self.app, room_id)?;
        if !state.typing_standing(account_id, channel_id) {
            return Ok(());
        }
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let signal = {
            let mut book = runtime.typing().state();
            let last_created_ms = book.last_created_ms;
            let room = book.rooms.entry(room_id).or_default();
            let last = room.local.get(&place).copied();
            let due = if typing {
                last.is_none_or(|last| {
                    last.stopped
                        || now_ms >= last.created_at_ms.saturating_add(TYPING_REPEAT_DUE_MS)
                        || super::space_presence::own_state_ahead(now_ms, last.created_at_ms)
                })
            } else {
                last.is_some_and(|last| !last.stopped)
            };
            if !due {
                return Ok(());
            }
            let created_at_ms = super::space_presence::next_own_stamp(now_ms, last_created_ms);
            let flags = if typing {
                TypingFlags::NONE
            } else {
                TypingFlags::STOPPED
            };
            let signal = device.sign_typing_signal(TypingSignalUnsigned {
                ext: hub_core::typing_signal::TypingSignalExt {
                    thread,
                    ..Default::default()
                },
                version: WireVersion::new(),
                room_id,
                channel_id,
                account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
                flags,
                created_at_ms,
            })?;
            room.local.insert(
                place,
                LocalTyping {
                    created_at_ms,
                    stopped: !typing,
                },
            );
            book.last_created_ms = created_at_ms;
            signal
        };
        let topic = signal.unsigned.topic()?;
        let frame = typing_frame(topic, signal);
        for queue in runtime
            .viewing()
            .viewer_queues(room_id, channel_id, &topic, None)
        {
            if let Err(error) = queue.enqueue_live(frame.clone()) {
                tracing::debug!(?error, "scoped typing: a frame did not encode");
            }
        }
        Ok(())
    }

    /// Who types in `channel_id` of `room_id` now (plan slice S45b), as a
    /// view shown after the channel's last change reads it: at most
    /// [`TYPING_MAX_HELD_PER_CHANNEL`] accounts, the local account left out,
    /// the most recent first; nobody while the typing-indicator setting is
    /// off.
    pub fn channel_typers(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Vec<AccountId>, ScopedRoomError> {
        self.thread_typers(room_id, channel_id, None)
    }

    /// [`Self::channel_typers`] of the thread `thread` names, or of the
    /// channel itself for `None`.
    pub fn thread_typers(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        thread: Option<RoomOperationId>,
    ) -> Result<Vec<AccountId>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let blocked = blocks::blocked_accounts(&self.app);
        let book = self.app.scoped_room_runtime.typing().state();
        if !book.enabled {
            return Ok(Vec::new());
        }
        Ok(book
            .rooms
            .get(&room_id)
            .map(|room| {
                shown(
                    room.typers((channel_id, thread), local_account_id),
                    &blocked,
                )
            })
            .unwrap_or_default())
    }

    /// Follows every change of a text channel's typers (plan slice S45b):
    /// nothing while the typing-indicator setting is off. A subscriber that
    /// lags reads [`Self::typing_snapshot`].
    #[must_use]
    pub fn subscribe_typing(&self) -> broadcast::Receiver<ScopedTypingChange> {
        self.app.scoped_room_runtime.typing().changes.subscribe()
    }

    /// Every text channel with typers now, each with its typers as
    /// [`Self::channel_typers`] gives them.
    pub fn typing_snapshot(&self) -> Result<Vec<ScopedTypingChange>, ScopedRoomError> {
        let local_account_id = self.local_account_id()?;
        let blocked = blocks::blocked_accounts(&self.app);
        Ok(self
            .app
            .scoped_room_runtime
            .typing()
            .snapshot(local_account_id, &blocked))
    }

    /// Whether this device sends and shows typing (plan slice S45b, ADR 0055
    /// owner decision 83); on until [`Self::set_typing_indicators`] turns it
    /// off.
    #[must_use]
    pub fn typing_indicators(&self) -> bool {
        self.app.scoped_room_runtime.typing().state().enabled
    }

    /// Turns the typing-indicator setting on or off (plan slice S45b, ADR
    /// 0055 owner decision 83). Off, this device sends nothing and shows
    /// nothing: every channel showing typers is told it has none, and its
    /// own signals end on their peers' deadlines.
    pub fn set_typing_indicators(&self, enabled: bool) {
        let local_account_id = self.local_account_id().ok();
        let blocked = blocks::blocked_accounts(&self.app);
        let typing = self.app.scoped_room_runtime.typing();
        let mut book = typing.state();
        if book.enabled == enabled {
            return;
        }
        if !enabled {
            let shown: Vec<(RoomId, Vec<TypingPlace>)> = book
                .rooms
                .iter()
                .map(|(room_id, room)| (*room_id, room.channels.keys().copied().collect()))
                .collect();
            for room in book.rooms.values_mut() {
                room.channels.clear();
                room.local.clear();
            }
            if let Some(local_account_id) = local_account_id {
                for (room_id, channels) in shown {
                    typing.announce(&book, room_id, &channels, local_account_id, &blocked);
                }
            }
        }
        book.enabled = enabled;
    }
}

/// Whether `signal` carries its author device's signature, by the device's
/// key in its account's current manifest.
fn signed_by_author(app: &Arc<HubApp>, signal: &SignedTypingSignal) -> bool {
    let unsigned = &signal.unsigned;
    let Ok(authority) = app
        .scoped_rooms()
        .resolve_authority(unsigned.room_id, unsigned.account_id)
    else {
        return false;
    };
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.device_id
                && entry.device_generation == unsigned.device_generation
        })
        .is_some_and(|entry| {
            hub_crypto::verify_typing_signal_signature(entry.signing_public_key, signal).is_ok()
        })
}

/// Where `unsigned` says its author types.
fn place_of(unsigned: &TypingSignalUnsigned) -> TypingPlace {
    (
        unsigned.channel_id,
        unsigned
            .ext
            .thread
            .filter(|thread| thread.as_bytes() != &[0; 32]),
    )
}

fn typing_frame(topic: RoomScopeId, signal: SignedTypingSignal) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::Typing { topic, signal },
    }
}

#[cfg(test)]
mod tests {
    //! One Space's typers on their own, fed signals that passed validation
    //! (plan slice S45b): what the watermarks, the rate and the cap admit,
    //! and how long a typer shows. `typing_tests` drives the book over real
    //! sessions.

    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; AccountId::BYTE_LEN])
    }

    fn channel() -> RoomChannelId {
        RoomChannelId::from_bytes([3; RoomChannelId::BYTE_LEN])
    }

    fn signal(
        account_byte: u8,
        device: u8,
        stopped: bool,
        created_at_ms: u64,
    ) -> TypingSignalUnsigned {
        TypingSignalUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([9; RoomId::BYTE_LEN]),
            channel_id: channel(),
            account_id: account(account_byte),
            device_id: DeviceId::from_bytes([device; DeviceId::BYTE_LEN]),
            device_generation: 1,
            flags: if stopped {
                TypingFlags::STOPPED
            } else {
                TypingFlags::NONE
            },
            created_at_ms,
        }
    }

    /// Takes `unsigned` when admitted; whether it was.
    fn take(room: &mut RoomTyping, unsigned: &TypingSignalUnsigned, now_ms: u64) -> bool {
        let admitted = room.admits(unsigned, now_ms);
        if admitted {
            room.accept(unsigned, now_ms);
        }
        admitted
    }

    /// docs/design/threads.md: a typer in a thread shows in that thread
    /// only, and typing in the channel moves it out of the thread.
    #[test]
    fn a_thread_typer_shows_in_its_thread_and_moves_with_its_author() {
        let mut room = RoomTyping::default();
        let thread = RoomOperationId::from_bytes([7; 32]);
        let mut in_thread = signal(1, 1, false, NOW);
        in_thread.ext.thread = Some(thread);
        assert!(take(&mut room, &in_thread, NOW));
        assert_eq!(
            room.typers((channel(), Some(thread)), account(9)),
            [account(1)]
        );
        assert!(room.typers((channel(), None), account(9)).is_empty());
        let in_channel = signal(1, 1, false, NOW + 5_000);
        assert!(take(&mut room, &in_channel, NOW + 5_000));
        assert!(
            room.typers((channel(), Some(thread)), account(9))
                .is_empty()
        );
        assert_eq!(room.typers((channel(), None), account(9)), [account(1)]);
    }

    /// Review finding P-1: a Space quiet long enough to hold no typing book
    /// refuses a `STOPPED` signal before its signature is ever checked, and
    /// takes a typing one.
    #[test]
    fn a_space_without_a_book_refuses_a_stop() {
        let typing = ScopedTyping::default();
        let room_id = RoomId::from_bytes([9; RoomId::BYTE_LEN]);
        assert!(!typing.wants(room_id, &signal(1, 1, true, NOW), NOW));
        assert!(typing.wants(room_id, &signal(1, 1, false, NOW), NOW));
    }

    /// Review finding P-1: a `STOPPED` signal is taken only as the
    /// successor of a typing signal of its device in the channel, so a flood
    /// of them is refused whole; one taken goes on only when it ended a
    /// typer, and a typer's repeat that leaves the list as it was changes
    /// nothing.
    #[test]
    fn a_stop_is_taken_only_after_a_typing_signal_and_forwarded_only_when_it_ends_one() {
        let mut room = RoomTyping::default();
        for step in 0..100 {
            let stop = signal(1, 1, true, NOW + step);
            assert!(!room.admits(&stop, NOW + step), "a stop without a signal");
        }
        assert!(room.watermarks.is_empty());

        let typing = signal(1, 1, false, NOW + 200);
        let taken = room.accept(&typing, NOW + 200);
        assert_eq!((!taken.changed.is_empty(), taken.forward), (true, true));
        let repeat_ms = NOW + 200 + TYPING_MIN_ACCEPT_INTERVAL_MS;
        let repeat = signal(1, 1, false, repeat_ms);
        assert!(room.admits(&repeat, repeat_ms));
        let taken = room.accept(&repeat, repeat_ms);
        // A repeat changes nothing here, but its peers need it.
        assert_eq!((!taken.changed.is_empty(), taken.forward), (false, true));

        let stop_ms = NOW + 300 + TYPING_MIN_ACCEPT_INTERVAL_MS;
        let stop = signal(1, 1, true, stop_ms);
        assert!(room.admits(&stop, stop_ms));
        let taken = room.accept(&stop, stop_ms);
        assert_eq!((!taken.changed.is_empty(), taken.forward), (true, true));
        let again = signal(1, 1, true, stop_ms + 1);
        assert!(!room.admits(&again, stop_ms + 1), "one stop per signal");

        // A stop after its typer expired is taken, but goes nowhere.
        let later_ms = stop_ms + TYPING_MIN_ACCEPT_INTERVAL_MS;
        assert!(take(&mut room, &signal(1, 1, false, later_ms), later_ms));
        let late_ms = later_ms + TYPING_DISPLAY_MS;
        room.sweep(late_ms);
        let late_stop = signal(1, 1, true, late_ms);
        assert!(room.admits(&late_stop, late_ms));
        let taken = room.accept(&late_stop, late_ms);
        assert_eq!((!taken.changed.is_empty(), taken.forward), (false, false));
    }

    /// Plan slice S45b: a signal at or below its device's watermark is a
    /// replay, and an account's next signal waits 2.5 seconds unless it
    /// stops.
    #[test]
    fn replays_and_hurried_signals_are_refused() {
        let mut room = RoomTyping::default();
        let first = signal(1, 1, false, NOW);
        assert!(take(&mut room, &first, NOW));
        assert!(!take(&mut room, &first, NOW + 3_000), "a replay");
        let hurried = signal(1, 1, false, NOW + 1_000);
        assert!(
            !take(&mut room, &hurried, NOW + 1_000),
            "too soon after the last"
        );
        let stopped = signal(1, 1, true, NOW + 1_100);
        assert!(
            take(&mut room, &stopped, NOW + 1_100),
            "stopping never waits"
        );
        assert!(room.typers((channel(), None), account(0xEE)).is_empty());
        let again = signal(1, 1, false, NOW + TYPING_MIN_ACCEPT_INTERVAL_MS);
        assert!(take(&mut room, &again, NOW + TYPING_MIN_ACCEPT_INTERVAL_MS));
        assert_eq!(
            room.typers((channel(), None), account(0xEE)),
            vec![account(1)]
        );
    }

    /// Plan slice S45b: a typer shows for eight seconds after its last
    /// signal, and only its own device's `STOPPED` ends it sooner: another
    /// device that never typed there cannot stop.
    #[test]
    fn a_typer_shows_for_eight_seconds_or_until_its_device_stops() {
        let mut room = RoomTyping::default();
        assert!(take(&mut room, &signal(1, 1, false, NOW), NOW));
        assert!(!take(&mut room, &signal(1, 2, true, NOW + 100), NOW + 100));
        assert_eq!(
            room.typers((channel(), None), account(0xEE)),
            vec![account(1)]
        );
        assert!(room.sweep(NOW + TYPING_DISPLAY_MS - 1).is_empty());
        assert_eq!(room.sweep(NOW + TYPING_DISPLAY_MS), vec![(channel(), None)]);
        assert!(room.typers((channel(), None), account(0xEE)).is_empty());

        assert!(take(
            &mut room,
            &signal(1, 1, false, NOW + 9_000),
            NOW + 9_000
        ));
        assert!(take(
            &mut room,
            &signal(1, 1, true, NOW + 9_100),
            NOW + 9_100
        ));
        assert!(room.typers((channel(), None), account(0xEE)).is_empty());
    }

    /// Plan slice S45b: a channel holds at most 32 typers; one past the cap
    /// is refused, and so is its stop, while a typer already held keeps
    /// typing and stops.
    #[test]
    fn a_channel_holds_at_most_thirty_two_typers() {
        let mut room = RoomTyping::default();
        let held = u8::try_from(TYPING_MAX_HELD_PER_CHANNEL).expect("the cap fits a byte");
        for byte in 1..=held {
            assert!(take(&mut room, &signal(byte, 1, false, NOW), NOW));
        }
        assert!(!take(&mut room, &signal(held + 1, 1, false, NOW), NOW));
        let later = NOW + TYPING_MIN_ACCEPT_INTERVAL_MS;
        assert!(take(&mut room, &signal(1, 1, false, later), later));
        assert!(!take(&mut room, &signal(held + 1, 1, true, later), later));
        assert!(take(&mut room, &signal(2, 1, true, later), later));
        assert!(take(&mut room, &signal(2, 1, false, later + 1), later + 1));
        assert_eq!(
            room.typers((channel(), None), account(0xEE)).len(),
            TYPING_MAX_HELD_PER_CHANNEL
        );
    }

    /// Plan slice S45b: typers list the most recent first, the local account
    /// left out.
    #[test]
    fn typers_list_the_most_recent_first_without_the_local_account() {
        let mut room = RoomTyping::default();
        assert!(take(&mut room, &signal(1, 1, false, NOW), NOW));
        assert!(take(&mut room, &signal(2, 1, false, NOW + 10), NOW + 10));
        assert!(take(&mut room, &signal(3, 1, false, NOW + 20), NOW + 20));
        assert_eq!(
            room.typers((channel(), None), account(2)),
            vec![account(3), account(1)]
        );
    }

    /// Plan slice S45b: a watermark outlives the display, until 30 seconds
    /// past its signal, so a replay within that is still refused.
    #[test]
    fn a_watermark_outlives_its_typer() {
        let mut room = RoomTyping::default();
        let first = signal(1, 1, false, NOW);
        assert!(take(&mut room, &first, NOW));
        room.sweep(NOW + TYPING_DISPLAY_MS);
        assert!(!take(&mut room, &first, NOW + TYPING_DISPLAY_MS));
        room.sweep(NOW + TYPING_MAX_AGE_MS);
        assert!(room.watermarks.is_empty());
    }

    /// Plan slice S40: a typer the local account blocked is left out of what
    /// is shown, the others kept in order, while the book still holds it.
    #[test]
    fn a_blocked_typer_is_not_shown() {
        let mut room = RoomTyping::default();
        assert!(take(&mut room, &signal(1, 1, false, NOW), NOW));
        assert!(take(&mut room, &signal(2, 1, false, NOW + 10), NOW + 10));
        assert!(take(&mut room, &signal(3, 1, false, NOW + 20), NOW + 20));
        let blocked =
            blocks::BlockedAccounts::Known(std::collections::BTreeSet::from([account(2)]));
        let typers = room.typers((channel(), None), account(0xEE));
        assert_eq!(shown(typers, &blocked), vec![account(3), account(1)]);
        assert_eq!(room.typers((channel(), None), account(0xEE)).len(), 3);
    }
}
