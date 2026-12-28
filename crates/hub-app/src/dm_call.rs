//! DM voice calls (`docs/design/dm-calls.md`): a call rings every device of
//! a friend over the live-audio handshake, the first accept wins, a ring
//! lasts 30 s, and this device holds one call at a time, a Space voice
//! channel's or a DM call's.
//!
//! ## Calls
//!
//! A call runs as one task that owns its rings. A caller's task dials every
//! active device of the callee at once and rings each that answers the
//! handshake (`crate::audio_runtime`'s ring admission); a callee device's
//! task answers the one ring it got. Each ring is a link task on its
//! connection (`link.rs`) carrying the call signals
//! ([`hub_net::live_audio::CallSignal`]) until the winning link runs the
//! call's media over the same connection. The task publishes the call's
//! [`DmCallView`] at every change, and hands the call's [`DmCallRecord`] to
//! the record sink when it ends.
//!
//! The caller rings for [`DM_CALL_RING_TIMEOUT`]; a callee device rings a
//! little longer, for a caller that vanished. A callee device that could not
//! be reached is dialed again every [`REDIAL_UNREACHED`] within the ring, one
//! dial at a time, so a phone that wakes for the call rings soon after it is
//! on the network, and a call to a friend who is offline says "calling" until
//! the ring ends and then ends unavailable. Beside the rings the caller
//! queues one offer, whose mailbox copy wakes the callee's closed devices
//! (`offer.rs`); it is withdrawn when the call is answered or ends, so
//! nothing is queued past the ring. A callee with no
//! device at all, a busy one, and one whose build lacks the call protocol
//! end the call at once.
//!
//! ## The network
//!
//! The account network attaches its endpoint at every start and holds the
//! returned [`DmCallNetwork`] for as long as it runs. Dropping it -- the
//! account network shutting down -- ends the call in progress and lets go of
//! the endpoint, whose UDP socket closes only once every clone of it is
//! gone: the next start binds the same port.
//!
//! ## The one-call slot
//!
//! This device holds at most one call: the Space voice channel it is in, or
//! a DM call from its start (caller) or its accept (callee) until it ends.
//! [`DmCallUseCases`] is the one place that enforces it: starting or
//! accepting a DM call and joining a voice channel
//! ([`DmCallUseCases::join_space_voice`]) all check it under one lock. An
//! incoming ring does not hold the slot, and neither does a Space voice
//! channel make the device busy: a ring reaches a device in a voice channel
//! and rings, and accepting it is refused [`DmCallError::AlreadyInCall`]
//! until the channel is left (the UI leaves it first). But this device takes
//! one DM call at a time: a ring that arrives while it holds a DM call or
//! rings for another is answered busy.

#[cfg(test)]
mod authority_tests;
mod cooldown;
mod link;
#[cfg(test)]
mod memory;
mod offer;
mod sibling_holds;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    ids::{AccountId, AudioSessionId, DeliveryId, DeviceId, IrohEndpointId},
    manifest::ActiveDeviceEntry,
    ring_holds::{RingHold, RingHolds},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr,
    live_audio::{CallSignal, LiveAudioClient, LiveAudioConnectError, LiveAudioSession},
};
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use cooldown::{RingCooldowns, RingEnd};
use link::{LinkCommand, LinkEvent, LinkId, RingSession};
use offer::{CallOffer, WithdrawnOffers};

use crate::{
    HubApp, HubAudioAuthority, LiveAudioMediaIo, StateInvalidation, StateInvalidationScope,
    audio_runtime::{
        RingTargetsError, dm_call_current_authority, dm_call_ring_targets, prepare_ring,
    },
};

/// How long a call rings before its caller gives up.
pub const DM_CALL_RING_TIMEOUT: Duration = Duration::from_secs(30);

/// #8: how long after a winner, a caller's hangup or the ring's end the caller
/// keeps dialling callee devices that have no link, so a phone that wakes
/// late hears the call was answered elsewhere or cancelled.
pub(crate) const LATE_RING_NOTIFY_WINDOW: Duration = Duration::from_secs(15);

/// How long a callee waits after admitting a ring for a final signal that
/// follows its handshake at once (a late dial after the call was answered
/// elsewhere or cancelled), before showing and notifying the ring.
const RING_SETTLE: Duration = Duration::from_millis(300);

/// #8: how long after the start of a dial that did not reach its device the
/// next one starts (see the module doc's "Calls"). A dial that waits out
/// [`REACH_TIMEOUT`] is followed after [`REDIAL_PAUSE`] instead. An
/// unanswered dial costs a few small packets, so ten of them in a ring weigh
/// nothing beside the call the caller's app already holds open; the callee's
/// closed phone sees none of them.
const REDIAL_UNREACHED: Duration = Duration::from_secs(3);

/// The least pause between two dials of one device.
const REDIAL_PAUSE: Duration = Duration::from_secs(1);

/// #8: the same for a device that answered and refused the ring, or did not
/// finish its handshake: asking it often gains nothing, yet a phone that just
/// woke may refuse only while it starts, and waits ten seconds for its ring
/// (`push_registration`'s `CALL_RING_WAIT`).
const REDIAL_REFUSED: Duration = Duration::from_secs(5);

/// How much longer a callee device rings than its caller, for a caller that
/// vanished without a word.
const CALLEE_RING_GRACE: Duration = Duration::from_secs(5);

/// US-04: how much shorter than the ring timeout a ring that a caller's
/// `CANCEL` ends may have rung here and still count as unanswered.
const CALLER_TIMEOUT_TOLERANCE: Duration = Duration::from_secs(2);

/// How long a callee device has to answer a dial at all. A transport resends
/// its first packet ever more rarely, so a long dial finds a phone that came
/// online meanwhile later than a new one does; this still leaves a first
/// contact through a relay 400 ms away, about six round trips, twice the
/// time it needs.
const REACH_TIMEOUT: Duration = Duration::from_secs(5);

/// How long dialing one callee device may take, its handshake included.
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);

/// A DM call's id: the live-audio session id every device it rings shares.
pub type DmCallId = AudioSessionId;

/// A local transport attachment lifetime, never signed or persisted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmCallOwner {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub attachment: u64,
}

/// A local explanation only; a remote private block is never inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmCallEndReason {
    BlockedLocally,
    ContactEnded,
    AuthorityChanged,
    /// Outgoing: no callee device could be dialed, and one refused the call
    /// protocol in the handshake (D7, `PeerLacksProtocol`): the callee needs
    /// to update. The outcome stays [`DmCallOutcome::Unavailable`].
    PeerNeedsUpdate,
}

/// Why one callee device was not rung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RingDialFailure {
    /// The device did not answer the dial.
    Unreachable,
    /// The device, or this one's own authority, refused the ring, or its
    /// handshake took too long.
    Refused,
    /// The device's build does not speak the call protocol (D7).
    PeerLacksProtocol,
}

/// Where this device's DM calls dial a callee device, by its endpoint id.
pub type DmCallAddresses = Arc<dyn Fn(IrohEndpointId) -> Option<IrohEndpointAddr> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmCallDirection {
    Outgoing,
    Incoming,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmCallPhase {
    /// Outgoing: the callee's devices are dialed and ring. Incoming: this
    /// device rings.
    Ringing,
    /// Incoming: accepted here, waiting for the caller to connect.
    Connecting,
    /// Media runs.
    InCall,
}

/// This device's current DM call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmCallView {
    pub owner: DmCallOwner,
    pub call_id: DmCallId,
    pub peer_account_id: AccountId,
    pub video: bool,
    pub direction: DmCallDirection,
    pub phase: DmCallPhase,
    /// When the call started ringing here, in Unix milliseconds.
    pub started_at_ms: u64,
    /// When its media started, in Unix milliseconds.
    pub connected_at_ms: Option<u64>,
    /// Outgoing: whether at least one device of the callee rings.
    pub peer_ringing: bool,
}

/// How a DM call ended, as this device saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmCallOutcome {
    /// Media ran, until either side hung up or the link was lost.
    Completed,
    /// Incoming: nobody answered here before the caller gave up, the ring
    /// timed out, or the caller vanished.
    Missed,
    /// Outgoing: no device answered within the ring timeout.
    NoAnswer,
    /// A callee device declined.
    Declined,
    /// Outgoing (US-04): the callee declined or missed this caller's recent
    /// rings and refused this one before it rang: "declined, try later".
    DeclinedTryLater,
    /// Outgoing: every device that could be reached was in a call.
    /// Incoming: the ring arrived while this device held or rang for a call.
    Busy,
    /// Outgoing: no device of the callee could be dialed.
    Unavailable,
    /// Outgoing: the caller hung up before an answer; incoming: this device
    /// hung up while connecting.
    Cancelled,
    /// Incoming: another device of this account accepted or declined.
    AnsweredElsewhere,
    /// The accepted call never got its media running.
    Failed,
}

/// One ended DM call, for this device's call log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmCallRecord {
    pub owner: DmCallOwner,
    pub end_reason: Option<DmCallEndReason>,
    pub call_id: DmCallId,
    pub peer_account_id: AccountId,
    pub video: bool,
    pub direction: DmCallDirection,
    pub outcome: DmCallOutcome,
    /// When the call started ringing here, in Unix milliseconds.
    pub started_at_ms: u64,
    /// When its media started, in Unix milliseconds.
    pub connected_at_ms: Option<u64>,
    pub ended_at_ms: u64,
    /// How long its media ran; 0 for a call that never connected.
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DmCallError {
    /// The one-call slot is held: by a Space voice channel or another DM
    /// call (see the module doc).
    #[error("this device is already in a call")]
    AlreadyInCall,
    #[error("the peer is not an accepted contact")]
    NotAContact,
    #[error("the account network is not running")]
    NetworkUnavailable,
    #[error("no such call rings here")]
    UnknownCall,
    #[error("the DM call state is unavailable")]
    Unavailable,
    /// US-04: the peer declined or missed this device's recent calls; it
    /// is not dialed until that cooldown passes.
    #[error("the peer declined recent calls; try later")]
    DeclinedTryLater,
}

/// Where rings go: the account network, or (tests) an in-memory one.
pub(crate) enum DmCallTransport {
    Live(LiveTransport),
    #[cfg(test)]
    Memory(memory::MemoryTransport),
}

/// The account network's side of DM calls: the endpoint rings dial out
/// from, this device and its account, and where callee devices are found.
pub(crate) struct LiveTransport {
    endpoint: IrohEndpoint,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    addresses: DmCallAddresses,
}

/// One callee device a call rings.
#[derive(Clone)]
pub(crate) enum RingTarget {
    Live(ActiveDeviceEntry),
    #[cfg(test)]
    Memory(hub_core::ids::DeviceId),
}

impl RingTarget {
    fn device_id(&self) -> DeviceId {
        match self {
            Self::Live(entry) => entry.device_id,
            #[cfg(test)]
            Self::Memory(device_id) => *device_id,
        }
    }

    /// Whether `self` names the same device generation as `other`.
    fn same_device(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Live(left), Self::Live(right)) => {
                left.device_id == right.device_id
                    && left.device_generation == right.device_generation
            }
            #[cfg(test)]
            (Self::Memory(left), Self::Memory(right)) => left == right,
            #[cfg(test)]
            _ => false,
        }
    }
}

/// Why a ring ended here without ringing or notifying.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RingTurnedAway {
    #[default]
    None,
    /// Refused here: this device held a call, or the peer is cooling down.
    Refused,
    /// The caller answered on another device.
    AnsweredElsewhere,
    /// The caller hung up or the ring ended before this device rang.
    Cancelled,
}

impl DmCallTransport {
    fn owner(&self, attachment: u64) -> DmCallOwner {
        match self {
            Self::Live(live) => DmCallOwner {
                account_id: live.account_id,
                device_id: live.device.device_id(),
                device_generation: live.device.generation(),
                attachment,
            },
            #[cfg(test)]
            Self::Memory(memory) => DmCallOwner {
                account_id: memory.account_id(),
                device_id: memory.device_id(),
                device_generation: 1,
                attachment,
            },
        }
    }
    fn authority(&self) -> Option<(AccountId, Arc<DeviceKeyBundle>)> {
        match self {
            Self::Live(live) => Some((live.account_id, Arc::clone(&live.device))),
            #[cfg(test)]
            Self::Memory(_) => None,
        }
    }
    const fn account_id(&self) -> AccountId {
        match self {
            Self::Live(live) => live.account_id,
            #[cfg(test)]
            Self::Memory(memory) => memory.account_id(),
        }
    }

    /// F4: signs `holds` as this device's ring-holds record, which its sibling devices fold
    /// into their own books; off the async worker, and a failure only costs that sharing.
    fn publish_ring_holds(&self, app: &Arc<HubApp>, holds: RingHolds) {
        match self {
            Self::Live(live) => {
                let app = Arc::clone(app);
                let device = Arc::clone(&live.device);
                tokio::task::spawn_blocking(move || {
                    if let Err(error) =
                        app.account_checkpoints()
                            .publish_ring_holds(&device, &holds, wall_ms())
                    {
                        tracing::debug!(?error, "dm call: ring holds were not published");
                    }
                });
            }
            #[cfg(test)]
            Self::Memory(memory) => memory.publish_ring_holds(holds),
        }
    }

    /// F4: when a sibling device of this account refuses `caller` until, by the latest
    /// ring-holds record each active sibling signed; `None` once every such hold ended.
    fn sibling_ring_hold(&self, app: &HubApp, caller: AccountId, now_ms: u64) -> Option<u64> {
        match self {
            Self::Live(live) => {
                sibling_holds::sibling_hold(app, live.account_id, &live.device, caller, now_ms)
            }
            #[cfg(test)]
            Self::Memory(memory) => memory.sibling_ring_hold(caller, now_ms),
        }
    }

    fn is_closed(&self) -> bool {
        match self {
            Self::Live(live) => live.endpoint.is_closed(),
            #[cfg(test)]
            Self::Memory(_) => false,
        }
    }

    fn targets(
        &self,
        app: &HubApp,
        peer_account_id: AccountId,
    ) -> Result<Vec<RingTarget>, DmCallError> {
        match self {
            Self::Live(live) => dm_call_ring_targets(app, live.account_id, peer_account_id)
                .map(|entries| entries.into_iter().map(RingTarget::Live).collect())
                .map_err(|error| match error {
                    RingTargetsError::NotAContact => DmCallError::NotAContact,
                    RingTargetsError::Unavailable => DmCallError::Unavailable,
                }),
            #[cfg(test)]
            Self::Memory(memory) => Ok(memory.targets(peer_account_id)),
        }
    }

    /// Queues the offer that wakes `peer_account_id`'s closed devices.
    fn wake_offer(&self, app: &Arc<HubApp>, peer_account_id: AccountId) -> Option<CallOffer> {
        match self {
            Self::Live(live) => Some(CallOffer::send(
                app,
                live.account_id,
                Arc::clone(&live.device),
                peer_account_id,
            )),
            #[cfg(test)]
            Self::Memory(_) => None,
        }
    }

    /// Dials `target` for call `call_id` and rings it; fails when it
    /// cannot be reached, refuses the handshake or lacks the protocol.
    async fn dial(
        self: Arc<Self>,
        app: Arc<HubApp>,
        call_id: DmCallId,
        peer_account_id: AccountId,
        target: RingTarget,
        video: bool,
    ) -> Result<RingSession, RingDialFailure> {
        match (&*self, target) {
            (Self::Live(live), RingTarget::Live(entry)) => {
                live.dial(app, call_id, peer_account_id, entry, video).await
            }
            #[cfg(test)]
            (Self::Memory(memory), RingTarget::Memory(device_id)) => {
                memory.dial(call_id, device_id, video).await
            }
            #[cfg(test)]
            _ => Err(RingDialFailure::Unreachable),
        }
    }
}

impl LiveTransport {
    async fn dial(
        &self,
        app: Arc<HubApp>,
        call_id: DmCallId,
        peer_account_id: AccountId,
        entry: ActiveDeviceEntry,
        video: bool,
    ) -> Result<RingSession, RingDialFailure> {
        let prepared = match prepare_ring(
            app,
            &self.endpoint,
            self.account_id,
            Arc::clone(&self.device),
            call_id,
            peer_account_id,
            &entry,
            video,
        )
        .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                tracing::info!(?error, "dm call: a ring was not prepared");
                return Err(RingDialFailure::Refused);
            }
        };
        let destination =
            (self.addresses)(entry.iroh_endpoint_id).ok_or(RingDialFailure::Unreachable)?;
        let client =
            LiveAudioClient::new(prepared.local_endpoint_id, Arc::new(prepared.authorization));
        match timeout(
            DIAL_TIMEOUT,
            client.connect_within(&self.endpoint, destination, prepared.hello, REACH_TIMEOUT),
        )
        .await
        {
            Ok(Ok(session)) => Ok(RingSession::Live(session)),
            Ok(Err(LiveAudioConnectError::Connect(error)))
                if error.peer_lacks_protocol().is_some() =>
            {
                tracing::debug!(?error, "dm call: a callee device lacks the call protocol");
                Err(RingDialFailure::PeerLacksProtocol)
            }
            Ok(Err(LiveAudioConnectError::Connect(error))) => {
                tracing::info!(?error, "dm call: a callee device was not reached");
                Err(RingDialFailure::Unreachable)
            }
            Ok(Err(LiveAudioConnectError::Handshake(error))) => {
                tracing::info!(?error, "dm call: a callee device refused the ring");
                Err(RingDialFailure::Refused)
            }
            Err(_) => {
                tracing::info!("dm call: a callee device's handshake timed out");
                Err(RingDialFailure::Refused)
            }
        }
    }
}

/// This device's DM calls, held by [`HubApp`].
pub(crate) struct DmCallRuntime {
    state: Mutex<DmCallState>,
    view: watch::Sender<Option<DmCallView>>,
    /// Told of every ring this device answered without ringing, and why.
    turned_away: watch::Sender<RingTurnedAway>,
}

impl Default for DmCallRuntime {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            view: watch::Sender::new(None),
            turned_away: watch::Sender::new(RingTurnedAway::None),
        }
    }
}

#[derive(Default)]
struct DmCallState {
    /// The attached transport, with the number it was attached as.
    transport: Option<(u64, Arc<DmCallTransport>)>,
    attachments: u64,
    call: Option<ActiveCall>,
    sink: Option<RecordSink>,
    /// US-04: callers this device refuses to ring for a while.
    incoming_cooldowns: RingCooldowns,
    /// US-04: callees this device does not dial for a while.
    outgoing_cooldowns: RingCooldowns,
    withdrawn_offers: WithdrawnOffers,
}

type RecordSink = Arc<dyn Fn(DmCallRecord) + Send + Sync>;

struct ActiveCall {
    view: DmCallView,
    /// Whether the call holds the one-call slot: an outgoing call from its
    /// start, an incoming one from its accept.
    holds_slot: bool,
    commands: mpsc::UnboundedSender<CallCommand>,
}

enum CallCommand {
    Accept(LiveAudioMediaIo),
    Decline,
    HangUp,
    /// The network the call runs on went away.
    Shutdown,
}

impl DmCallRuntime {
    fn state(&self) -> MutexGuard<'_, DmCallState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, state: &DmCallState) {
        self.view
            .send_replace(state.call.as_ref().map(|call| call.view));
    }

    fn note_turned_away(&self, reason: RingTurnedAway) {
        self.turned_away.send_replace(reason);
    }

    /// Removes `call_id`, which never showed itself here, without a record or
    /// a view change.
    fn discard_unpublished(&self, call_id: DmCallId) {
        let mut state = self.state();
        if state
            .call
            .as_ref()
            .is_some_and(|call| call.view.call_id == call_id)
        {
            if state.call.as_ref().is_some_and(|call| call.holds_slot) {
                state.incoming_cooldowns.call_ended();
            }
            state.call = None;
        }
    }

    /// Changes call `call_id`'s view, if it is still the current call.
    fn update(&self, call_id: DmCallId, change: impl FnOnce(&mut DmCallView)) {
        let mut state = self.state();
        if let Some(call) = state
            .call
            .as_mut()
            .filter(|call| call.view.call_id == call_id)
        {
            change(&mut call.view);
            self.publish(&state);
        }
    }

    /// Ends call `call_id`: hands its record to the sink, then frees the
    /// slot and the current call if it still is that call.
    fn end(&self, call_id: DmCallId, record: DmCallRecord) {
        let sink = self.state().sink.clone();
        if let Some(sink) = sink {
            sink(record);
        }
        let mut state = self.state();
        if state
            .call
            .as_ref()
            .is_some_and(|call| call.view.call_id == call_id)
        {
            // L4: the rings it answered busy hold no one off any longer.
            if state.call.as_ref().is_some_and(|call| call.holds_slot) {
                state.incoming_cooldowns.call_ended();
            }
            state.call = None;
            self.publish(&state);
        }
    }

    /// US-04: books how a ring with the call's peer ended (see `cooldown.rs`):
    /// `incoming` is how an incoming ring ended; an outgoing one is read from
    /// its outcome, and its own cancel books nothing.
    fn settle_cooldown(&self, view: DmCallView, outcome: DmCallOutcome, incoming: Option<RingEnd>) {
        let mut state = self.state();
        let now = Instant::now();
        let peer = view.peer_account_id;
        if view.connected_at_ms.is_some() {
            state.incoming_cooldowns.forget(peer);
            state.outgoing_cooldowns.forget(peer);
            return;
        }
        let (book, end) = match (view.direction, outcome) {
            (DmCallDirection::Incoming, _) => match incoming {
                Some(end) => (&mut state.incoming_cooldowns, end),
                None => return,
            },
            (DmCallDirection::Outgoing, DmCallOutcome::Declined) => {
                (&mut state.outgoing_cooldowns, RingEnd::Declined)
            }
            (DmCallDirection::Outgoing, DmCallOutcome::NoAnswer) => {
                (&mut state.outgoing_cooldowns, RingEnd::Missed)
            }
            (DmCallDirection::Outgoing, DmCallOutcome::DeclinedTryLater) => {
                (&mut state.outgoing_cooldowns, RingEnd::TryLater)
            }
            _ => return,
        };
        book.ended(peer, end, now);
    }

    /// F4: whether a ring from `peer` is refused here: by this device's own book, or by a
    /// sibling device's signed hold, which this device then keeps in its own book too.
    fn ring_refused(&self, app: &HubApp, transport: &DmCallTransport, peer: AccountId) -> bool {
        let now = Instant::now();
        if self.state().incoming_cooldowns.ring(peer, now).is_some() {
            return true;
        }
        let wall = wall_ms();
        let Some(until_ms) = transport.sibling_ring_hold(app, peer, wall) else {
            return false;
        };
        let left = Duration::from_millis(until_ms.saturating_sub(wall)).min(cooldown::DECLINE_MAX);
        self.state()
            .incoming_cooldowns
            .hold_until(peer, now + left, now);
        true
    }

    /// F4: this device's ring-holds record now: every caller its book still holds off.
    fn ring_holds_record(&self) -> RingHolds {
        let now = Instant::now();
        let wall = wall_ms();
        let state = self.state();
        RingHolds::active(
            state
                .incoming_cooldowns
                .holds(now)
                .map(|(caller, until)| RingHold {
                    caller,
                    until_ms: wall.saturating_add(
                        u64::try_from(until.duration_since(now).as_millis()).unwrap_or(u64::MAX),
                    ),
                }),
            wall,
        )
    }

    /// Remembers that `offer`'s call was answered or ended (`offer.rs`).
    pub(crate) fn offer_withdrawn(&self, offer: DeliveryId) {
        self.state().withdrawn_offers.add(offer);
    }

    /// Whether `offer`'s call was answered or ended, so no copy of it may
    /// leave any more.
    pub(crate) fn is_offer_withdrawn(&self, offer: DeliveryId) -> bool {
        self.state().withdrawn_offers.contains(offer)
    }

    /// Hands a call that never ran to the sink.
    fn record(&self, record: DmCallRecord) {
        let sink = self.state().sink.clone();
        if let Some(sink) = sink {
            sink(record);
        }
    }

    /// Detaches the transport attached as `attachment`, ending the call in
    /// progress; nothing once another transport replaced it.
    fn detach(&self, attachment: u64) {
        let detached = {
            let mut state = self.state();
            if state
                .transport
                .as_ref()
                .is_none_or(|(attached, _)| *attached != attachment)
            {
                return;
            }
            if let Some(call) = state.call.as_ref() {
                let _ = call.commands.send(CallCommand::Shutdown);
            }
            state.transport.take()
        };
        drop(detached);
    }
}

/// The account network attached to this device's DM calls (see the module
/// doc's "The network"): dropping it detaches it.
#[must_use = "dropping it detaches the DM call network at once"]
pub struct DmCallNetwork {
    app: Weak<HubApp>,
    attachment: u64,
}

impl Drop for DmCallNetwork {
    fn drop(&mut self) {
        if let Some(app) = self.app.upgrade() {
            app.dm_calls.detach(self.attachment);
        }
    }
}

/// DM calls' use cases (see the module doc).
pub struct DmCallUseCases {
    app: Arc<HubApp>,
}

impl DmCallUseCases {
    pub(crate) const fn new(app: Arc<HubApp>) -> Self {
        Self { app }
    }

    fn runtime(&self) -> &DmCallRuntime {
        &self.app.dm_calls
    }

    /// Attaches `transport` in place of any other; returns the number it is
    /// attached as.
    pub(crate) fn attach(&self, transport: DmCallTransport) -> u64 {
        let mut state = self.runtime().state();
        state.attachments += 1;
        let attachment = state.attachments;
        state.transport = Some((attachment, Arc::new(transport)));
        attachment
    }

    /// Rings go out from `endpoint`, this device's account endpoint, as
    /// `device` of `account_id`, finding each callee device at
    /// `addresses`, until the returned [`DmCallNetwork`] is dropped (see the
    /// module doc's "The network"). The account network attaches it at every
    /// start.
    pub fn attach_network(
        &self,
        endpoint: IrohEndpoint,
        account_id: AccountId,
        device: Arc<DeviceKeyBundle>,
        addresses: DmCallAddresses,
    ) -> DmCallNetwork {
        let attachment = self.attach(DmCallTransport::Live(LiveTransport {
            endpoint,
            account_id,
            device,
            addresses,
        }));
        DmCallNetwork {
            app: Arc::downgrade(&self.app),
            attachment,
        }
    }

    /// The endpoint the attached account network rings from, which a ring's
    /// admission refreshes a contact's authority over; `None` while no
    /// account network is attached.
    pub(crate) fn network_endpoint(&self) -> Option<IrohEndpoint> {
        let state = self.runtime().state();
        match state.transport.as_ref().map(|(_, transport)| &**transport) {
            Some(DmCallTransport::Live(live)) => Some(live.endpoint.clone()),
            _ => None,
        }
    }

    /// Hands every ended call's record to `sink`, from then on.
    pub fn set_record_sink(&self, sink: impl Fn(DmCallRecord) + Send + Sync + 'static) {
        self.runtime().state().sink = Some(Arc::new(sink));
    }

    /// This device's current DM call.
    #[must_use]
    pub fn current(&self) -> Option<DmCallView> {
        *self.runtime().view.borrow()
    }

    #[must_use]
    pub fn owner(&self) -> Option<DmCallOwner> {
        let state = self.runtime().state();
        state
            .transport
            .as_ref()
            .map(|(attachment, transport)| transport.owner(*attachment))
    }

    /// Follows this device's current DM call.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<DmCallView>> {
        self.runtime().view.subscribe()
    }

    /// Follows the rings this device turns away without ringing: from a
    /// caller it holds off, while it is in another call, or because the call
    /// was answered elsewhere or cancelled before it showed itself here.
    pub fn subscribe_turned_away(&self) -> watch::Receiver<RingTurnedAway> {
        self.runtime().turned_away.subscribe()
    }

    /// Runs `join` -- joining a Space voice channel -- unless a DM call
    /// holds the one-call slot; refused `AlreadyInCall` then.
    pub fn join_space_voice<T>(&self, join: impl FnOnce() -> T) -> Result<T, DmCallError> {
        let state = self.runtime().state();
        if state.call.as_ref().is_some_and(|call| call.holds_slot) {
            return Err(DmCallError::AlreadyInCall);
        }
        let joined = join();
        drop(state);
        Ok(joined)
    }

    /// Calls `peer_account_id`, an accepted contact, ringing every device of
    /// it; `media` carries the call once a device accepts. Refused
    /// `AlreadyInCall` while this device holds or rings for a call.
    pub fn start(
        &self,
        peer_account_id: AccountId,
        media: LiveAudioMediaIo,
    ) -> Result<DmCallView, DmCallError> {
        let owner = self.owner().ok_or(DmCallError::NetworkUnavailable)?;
        self.start_for_owner(owner, peer_account_id, media, false)
    }

    pub fn start_for_owner(
        &self,
        expected: DmCallOwner,
        peer_account_id: AccountId,
        media: LiveAudioMediaIo,
        video: bool,
    ) -> Result<DmCallView, DmCallError> {
        // Listen before the first authority read: a decision racing it remains queued.
        let invalidations = self.app.subscribe_state_invalidations();
        let peer_authority = self.app.subscribe_peer_authority_changes();
        let (attachment, transport) = {
            let state = self.runtime().state();
            self.require_free_slot(&state)?;
            state
                .transport
                .as_ref()
                .map(|(attachment, transport)| (*attachment, Arc::clone(transport)))
                .filter(|(_, transport)| !transport.is_closed())
                .ok_or(DmCallError::NetworkUnavailable)?
        };
        let owner = transport.owner(attachment);
        if owner != expected {
            return Err(DmCallError::UnknownCall);
        }
        let authority = transport.authority();
        if let Some((account, device)) = &authority {
            dm_call_current_authority(&self.app, *account, device, peer_account_id).map_err(
                |reason| match reason {
                    DmCallEndReason::BlockedLocally | DmCallEndReason::ContactEnded => {
                        DmCallError::NotAContact
                    }
                    DmCallEndReason::AuthorityChanged | DmCallEndReason::PeerNeedsUpdate => {
                        DmCallError::Unavailable
                    }
                },
            )?;
        }
        if peer_account_id == transport.account_id() {
            return Err(DmCallError::NotAContact);
        }
        if self
            .runtime()
            .state()
            .outgoing_cooldowns
            .ring(peer_account_id, Instant::now())
            .is_some()
        {
            return Err(DmCallError::DeclinedTryLater);
        }
        let targets = transport.targets(&self.app, peer_account_id)?;
        let call_id = fresh_call_id()?;
        let view = DmCallView {
            owner,
            call_id,
            peer_account_id,
            video,
            direction: DmCallDirection::Outgoing,
            phase: DmCallPhase::Ringing,
            started_at_ms: wall_ms(),
            connected_at_ms: None,
            peer_ringing: false,
        };
        let (commands, receiver) = mpsc::unbounded_channel();
        {
            let mut state = self.runtime().state();
            self.require_free_slot(&state)?;
            if state
                .transport
                .as_ref()
                .is_none_or(|(current, _)| *current != attachment)
            {
                return Err(DmCallError::NetworkUnavailable);
            }
            state.call = Some(ActiveCall {
                view,
                holds_slot: true,
                commands,
            });
            // Calling the peer is wanting to hear from it: its rings here
            // are welcome again.
            state.incoming_cooldowns.forget(peer_account_id);
            self.runtime().publish(&state);
        }
        let call = Call::new(
            &self.app,
            view,
            Some(media),
            authority,
            invalidations,
            peer_authority,
        );
        tokio::spawn(call.run_outgoing(transport, targets, receiver));
        Ok(view)
    }

    /// Accepts call `call_id`, which rings here; `media` carries it. Refused
    /// `AlreadyInCall` while this device is in a Space voice channel.
    pub fn accept(
        &self,
        call_id: DmCallId,
        media: LiveAudioMediaIo,
    ) -> Result<DmCallView, DmCallError> {
        let owner = self
            .current()
            .filter(|view| view.call_id == call_id)
            .map(|view| view.owner)
            .ok_or(DmCallError::UnknownCall)?;
        self.accept_for_owner(owner, call_id, media)
    }

    pub fn accept_for_owner(
        &self,
        owner: DmCallOwner,
        call_id: DmCallId,
        media: LiveAudioMediaIo,
    ) -> Result<DmCallView, DmCallError> {
        let mut state = self.runtime().state();
        if !state
            .transport
            .as_ref()
            .is_some_and(|(attachment, transport)| transport.owner(*attachment) == owner)
        {
            return Err(DmCallError::UnknownCall);
        }
        let in_voice_channel = self.app.scoped_rooms().local_voice_channel().is_some();
        let call = state
            .call
            .as_mut()
            .filter(|call| {
                call.view.call_id == call_id
                    && call.view.owner == owner
                    && is_ringing_here(call.view)
            })
            .ok_or(DmCallError::UnknownCall)?;
        if in_voice_channel {
            return Err(DmCallError::AlreadyInCall);
        }
        // Accepting ends a mini app's live session, as starting does.
        let _ = self.app.scoped_rooms().leave_app_realtime();
        call.commands
            .send(CallCommand::Accept(media))
            .map_err(|_| DmCallError::UnknownCall)?;
        call.holds_slot = true;
        call.view.phase = DmCallPhase::Connecting;
        let view = call.view;
        self.runtime().publish(&state);
        Ok(view)
    }

    /// Declines call `call_id`, which rings here.
    pub fn decline(&self, call_id: DmCallId) -> Result<(), DmCallError> {
        let owner = self
            .current()
            .filter(|view| view.call_id == call_id)
            .map(|view| view.owner)
            .ok_or(DmCallError::UnknownCall)?;
        self.decline_for_owner(owner, call_id)
    }
    pub fn decline_for_owner(
        &self,
        owner: DmCallOwner,
        call_id: DmCallId,
    ) -> Result<(), DmCallError> {
        let state = self.runtime().state();
        state
            .call
            .as_ref()
            .filter(|call| {
                call.view.call_id == call_id
                    && call.view.owner == owner
                    && is_ringing_here(call.view)
            })
            .ok_or(DmCallError::UnknownCall)?
            .commands
            .send(CallCommand::Decline)
            .map_err(|_| DmCallError::UnknownCall)
    }

    /// Hangs up the current DM call, whatever its phase: an incoming ring is
    /// declined. Nothing without a call.
    pub fn hang_up(&self) {
        if let Some(call) = self.runtime().state().call.as_ref() {
            let _ = call.commands.send(CallCommand::HangUp);
        }
    }

    /// IPC rollback/user actions target one captured call, never whichever call
    /// replaced it while a platform device operation was outstanding.
    pub fn hang_up_for_owner(
        &self,
        owner: DmCallOwner,
        call_id: DmCallId,
    ) -> Result<(), DmCallError> {
        let state = self.runtime().state();
        let call = state
            .call
            .as_ref()
            .filter(|call| call.view.owner == owner && call.view.call_id == call_id)
            .ok_or(DmCallError::UnknownCall)?;
        call.commands
            .send(CallCommand::HangUp)
            .map_err(|_| DmCallError::UnknownCall)
    }

    fn require_free_slot(&self, state: &DmCallState) -> Result<(), DmCallError> {
        // A mini app's live session is no call: a DM call ends it first, so
        // its silent media never holds the voice session (note 33, S7r3).
        if state.call.is_none() {
            let _ = self.app.scoped_rooms().leave_app_realtime();
        }
        if state.call.is_some() || self.app.scoped_rooms().local_voice_channel().is_some() {
            return Err(DmCallError::AlreadyInCall);
        }
        Ok(())
    }
}

const fn is_ringing_here(view: DmCallView) -> bool {
    matches!(view.direction, DmCallDirection::Incoming)
        && matches!(view.phase, DmCallPhase::Ringing)
}

/// A DM call ring the live-audio responder admitted: this device rings, or
/// answers busy.
pub(crate) fn ring_arrived(app: &Arc<HubApp>, session: LiveAudioSession<HubAudioAuthority>) {
    let peer_account_id = session.authorization().peer_account_id();
    let hello = &session.transcript().hello_transcript.initiator_hello;
    let call_id = hello.parameters.context.session_id;
    let video = hello.ext.video.is_some();
    incoming_ring(
        app,
        RingSession::Live(session),
        peer_account_id,
        call_id,
        video,
    );
}

fn incoming_ring(
    app: &Arc<HubApp>,
    session: RingSession,
    peer_account_id: AccountId,
    call_id: DmCallId,
    video: bool,
) {
    let invalidations = app.subscribe_state_invalidations();
    let peer_authority = app.subscribe_peer_authority_changes();
    if session
        .authority()
        .is_some_and(|authority| authority.revalidate().is_err())
    {
        drop(session);
        return;
    }
    let authority = session
        .authority()
        .map(|authority| (authority.local_account_id(), authority.local_device()));
    if let Some((account, device)) = &authority
        && dm_call_current_authority(app, *account, device, peer_account_id).is_err()
    {
        drop(session);
        return;
    }
    let runtime = &app.dm_calls;
    let Some(owner) = app.dm_calls().owner() else {
        drop(session);
        return;
    };
    if authority.as_ref().is_some_and(|(account, device)| {
        *account != owner.account_id
            || device.device_id() != owner.device_id
            || device.generation() != owner.device_generation
    }) {
        drop(session);
        return;
    }
    // US-04/F4: a caller this device, or a sibling device of this account,
    // still holds off is refused before anything rings or notifies here, and
    // without a record.
    let transport = runtime
        .state()
        .transport
        .as_ref()
        .filter(|(current, _)| *current == owner.attachment)
        .map(|(_, transport)| Arc::clone(transport));
    if transport
        .as_ref()
        .is_some_and(|transport| runtime.ring_refused(app, transport, peer_account_id))
    {
        link::answer(session, CallSignal::Decline);
        runtime.note_turned_away(RingTurnedAway::Refused);
        return;
    }
    let now_ms = wall_ms();
    let view = DmCallView {
        owner,
        call_id,
        peer_account_id,
        video,
        direction: DmCallDirection::Incoming,
        phase: DmCallPhase::Ringing,
        started_at_ms: now_ms,
        connected_at_ms: None,
        peer_ringing: false,
    };
    let receiver = {
        let mut state = runtime.state();
        if state
            .transport
            .as_ref()
            .is_none_or(|(current, _)| *current != owner.attachment)
        {
            drop(state);
            drop(session);
            return;
        }
        // Busy only for a DM call this device holds or rings for: a Space voice channel it is in
        // does not answer the ring busy (accepting it leaves the channel first).
        // Crossed calls from the same two people keep the smaller initiator.
        // Calls cannot target this account, so account ordering already decides
        // the lexicographic (account, device) tie-break without a new wire field.
        // Only a ringing outgoing call may yield; connected/unrelated calls stay busy.
        let yields_crossed_call = state.call.as_ref().is_some_and(|active| {
            active.view.direction == DmCallDirection::Outgoing
                && active.view.phase == DmCallPhase::Ringing
                && active.view.peer_account_id == peer_account_id
                && active.view.owner.account_id > peer_account_id
        });
        if yields_crossed_call && let Some(old) = state.call.take() {
            let _ = old.commands.send(CallCommand::HangUp);
            // The new ring shows itself only after its settle wait, so clear the old view now.
            runtime.publish(&state);
        }
        if state.call.is_some() {
            None
        } else {
            let (commands, receiver) = mpsc::unbounded_channel();
            state.call = Some(ActiveCall {
                view,
                holds_slot: false,
                commands,
            });
            // #8: the call publishes and rings only once the call task's settle wait ends.
            Some(receiver)
        }
    };
    let Some(receiver) = receiver else {
        link::answer(session, CallSignal::Busy);
        runtime.note_turned_away(RingTurnedAway::Refused);
        // L4: a peer ringing again and again through this device's call is
        // held off after the first busy answer.
        runtime
            .state()
            .incoming_cooldowns
            .busy(peer_account_id, Instant::now());
        runtime.record(DmCallRecord {
            owner,
            end_reason: None,
            call_id,
            peer_account_id,
            video,
            direction: DmCallDirection::Incoming,
            outcome: DmCallOutcome::Busy,
            started_at_ms: now_ms,
            connected_at_ms: None,
            ended_at_ms: now_ms,
            duration_ms: 0,
        });
        return;
    };
    let call = Call::new(app, view, None, authority, invalidations, peer_authority);
    tokio::spawn(call.run_incoming(session, receiver));
}

/// One call's task (see the module doc's "Calls").
struct Call {
    app: Arc<HubApp>,
    view: DmCallView,
    events: mpsc::UnboundedReceiver<(LinkId, LinkEvent)>,
    event_sender: mpsc::UnboundedSender<(LinkId, LinkEvent)>,
    links: BTreeMap<LinkId, mpsc::UnboundedSender<LinkCommand>>,
    next_link: LinkId,
    /// The link media runs on, once a device accepted.
    winner: Option<LinkId>,
    /// The call's media until it runs on the winning link.
    media: Option<LiveAudioMediaIo>,
    /// Stops the media once it runs.
    media_stop: Option<CancellationToken>,
    /// When media started.
    connected: Option<Instant>,
    /// Outgoing: the dials still running, stopped when the call ends so
    /// none keeps the endpoint.
    dials: Vec<JoinHandle<()>>,
    /// Outgoing: whether a callee device rang, whether one was busy, and
    /// whether one lacks the call protocol (D7).
    rang: bool,
    busy: bool,
    peer_lacks_protocol: bool,
    /// Outgoing: the links that sent `RINGING`; a `DECLINE` from any other
    /// is a callee device cooling down (US-04), which sets `cooling`.
    ringing_links: BTreeSet<LinkId>,
    cooling: bool,
    /// Incoming (US-04): when this device started ringing, and how the ring
    /// ended for the cooldown book; `None` for an end that is no ring's
    /// (the network went away, the call connected).
    ringing_since: Instant,
    incoming_ring_end: Option<RingEnd>,
    authority: Option<(AccountId, Arc<DeviceKeyBundle>)>,
    invalidations: broadcast::Receiver<StateInvalidation>,
    invalidations_open: bool,
    peer_authority: broadcast::Receiver<AccountId>,
    peer_authority_open: bool,
    link_authorities: BTreeMap<LinkId, HubAudioAuthority>,
    end_reason: Option<DmCallEndReason>,
    pending_dials: usize,
    /// Outgoing: the devices to dial again, and when. A device is here or
    /// being dialed, never both.
    redials: Vec<(Instant, RingTarget)>,
    /// Outgoing: devices that got a link at least once; they are not dialed again.
    linked_targets: BTreeSet<DeviceId>,
    /// Outgoing: devices with a dial in flight, and when it started.
    dialing: BTreeMap<DeviceId, Instant>,
    /// Outgoing: when a device accepted, from which late dialling is bounded.
    winner_since: Option<Instant>,
    /// Outgoing: whether the caller cancelled the ring (`Cancel` sent or timed out).
    cancel_sent: bool,
    /// Outgoing: the attached network, for late dialling after the call ends.
    late_transport: Option<Weak<DmCallTransport>>,
    lost_ring_authority: bool,
}

/// How one dial ended.
struct Dialed {
    target: RingTarget,
    started: Instant,
    session: Result<RingSession, RingDialFailure>,
}

impl Call {
    fn new(
        app: &Arc<HubApp>,
        view: DmCallView,
        media: Option<LiveAudioMediaIo>,
        authority: Option<(AccountId, Arc<DeviceKeyBundle>)>,
        invalidations: broadcast::Receiver<StateInvalidation>,
        peer_authority: broadcast::Receiver<AccountId>,
    ) -> Self {
        let (event_sender, events) = mpsc::unbounded_channel();
        Self {
            app: Arc::clone(app),
            view,
            events,
            event_sender,
            links: BTreeMap::new(),
            next_link: 1,
            winner: None,
            media,
            media_stop: None,
            connected: None,
            dials: Vec::new(),
            rang: false,
            busy: false,
            peer_lacks_protocol: false,
            ringing_links: BTreeSet::new(),
            cooling: false,
            ringing_since: Instant::now(),
            incoming_ring_end: None,
            authority,
            invalidations,
            invalidations_open: true,
            peer_authority,
            peer_authority_open: true,
            link_authorities: BTreeMap::new(),
            end_reason: None,
            pending_dials: 0,
            redials: Vec::new(),
            linked_targets: BTreeSet::new(),
            dialing: BTreeMap::new(),
            winner_since: None,
            cancel_sent: false,
            late_transport: None,
            lost_ring_authority: false,
        }
    }

    fn add_link(&mut self, session: RingSession) -> LinkId {
        let id = self.next_link;
        self.next_link += 1;
        if let Some(authority) = session.authority() {
            self.link_authorities.insert(id, authority.clone());
        }
        let commands = link::spawn(id, session, self.event_sender.clone());
        self.links.insert(id, commands);
        id
    }

    fn send(&self, link: LinkId, command: LinkCommand) {
        if let Some(commands) = self.links.get(&link) {
            let _ = commands.send(command);
        }
    }

    /// Sends `signal` to every link and lets them go.
    fn signal_all(&mut self, signal: CallSignal) {
        for commands in std::mem::take(&mut self.links).into_values() {
            let _ = commands.send(LinkCommand::Signal(signal));
        }
    }

    fn recheck(&mut self, link: Option<LinkId>) -> Result<(), DmCallOutcome> {
        let mut reason = self.authority.as_ref().and_then(|(account, device)| {
            dm_call_current_authority(&self.app, *account, device, self.view.peer_account_id).err()
        });
        if reason.is_none()
            && link
                .or(self.winner)
                .and_then(|link| self.link_authorities.get(&link))
                .is_some_and(|authority| authority.revalidate().is_err())
        {
            reason = Some(DmCallEndReason::AuthorityChanged);
        }
        if reason.is_none() && self.winner.is_none() && link.is_none() {
            let invalid: Vec<_> = self
                .link_authorities
                .iter()
                .filter(|(id, authority)| {
                    self.links.contains_key(id) && authority.revalidate().is_err()
                })
                .map(|(id, _)| *id)
                .collect();
            let removed = !invalid.is_empty();
            self.retire_ring_links(&invalid);
            if removed && self.links.is_empty() && self.pending_dials == 0 {
                reason = Some(DmCallEndReason::AuthorityChanged);
            }
        }
        if let Some(reason) = reason {
            self.end_reason = Some(reason);
            if self.winner.is_none() {
                self.signal_all(if self.view.direction == DmCallDirection::Outgoing {
                    CallSignal::Cancel
                } else {
                    CallSignal::Decline
                });
            }
            Err(if self.connected.is_some() {
                DmCallOutcome::Completed
            } else {
                DmCallOutcome::Cancelled
            })
        } else {
            Ok(())
        }
    }

    fn retire_ring_links(&mut self, invalid: &[LinkId]) {
        for id in invalid {
            self.links.remove(id);
            self.link_authorities.remove(id);
        }
        self.lost_ring_authority |= !invalid.is_empty();
    }
    fn late_redial_open(&self, at: Instant) -> bool {
        match (self.winner, self.winner_since) {
            (None, _) => true,
            (Some(_), Some(winner)) => at < winner + LATE_RING_NOTIFY_WINDOW,
            (Some(_), None) => false,
        }
    }

    fn dial_finished(&mut self, dialed: Dialed) {
        let Dialed {
            target,
            started,
            session,
        } = dialed;
        self.pending_dials = self.pending_dials.saturating_sub(1);
        let device_id = target.device_id();
        self.dialing.remove(&device_id);
        let again = match &session {
            Ok(_) => None,
            Err(RingDialFailure::PeerLacksProtocol) => {
                self.peer_lacks_protocol = true;
                None
            }
            Err(RingDialFailure::Unreachable) => Some(REDIAL_UNREACHED),
            Err(RingDialFailure::Refused) => Some(REDIAL_REFUSED),
        };
        if let Some(after) = again {
            let at = (started + after).max(Instant::now() + REDIAL_PAUSE);
            if self.late_redial_open(at) {
                self.redials.push((at, target));
            }
        }
        if let Ok(session) = session {
            self.linked_targets.insert(device_id);
            if session
                .authority()
                .is_some_and(|authority| authority.revalidate().is_err())
            {
                self.lost_ring_authority = true;
                return;
            }
            // Another device already answered while this one was still dialed:
            // it hears at once that the call was answered elsewhere, and never
            // becomes a ring of this call.
            if self.winner.is_some() {
                link::answer(session, CallSignal::AnsweredElsewhere);
                return;
            }
            self.add_link(session);
        }
    }

    fn invalidated(
        &mut self,
        event: Result<StateInvalidation, broadcast::error::RecvError>,
    ) -> Result<(), DmCallOutcome> {
        match event {
            Ok(event)
                if event.account_id == self.view.owner.account_id
                    && event.scopes.as_slice().iter().any(|scope| {
                        matches!(
                            scope,
                            StateInvalidationScope::AccountProjection
                                | StateInvalidationScope::NetworkRoutes
                        )
                    }) =>
            {
                self.recheck(None)
            }
            Err(broadcast::error::RecvError::Lagged(_)) => self.recheck(None),
            Err(broadcast::error::RecvError::Closed) => {
                self.invalidations_open = false;
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn peer_changed(
        &mut self,
        event: Result<AccountId, broadcast::error::RecvError>,
    ) -> Result<(), DmCallOutcome> {
        match event {
            Ok(peer) if peer == self.view.peer_account_id => self.recheck(None),
            Err(broadcast::error::RecvError::Lagged(_)) => self.recheck(None),
            Err(broadcast::error::RecvError::Closed) => {
                self.peer_authority_open = false;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut DmCallView)) {
        change(&mut self.view);
        let view = self.view;
        self.app
            .dm_calls
            .update(view.call_id, |current| *current = view);
    }

    /// Hands the call's media to `link` as `command` (`Connect` from the
    /// caller, `Media` on the callee): the call is in progress.
    fn start_media(
        &mut self,
        link: LinkId,
        command: fn(LiveAudioMediaIo) -> LinkCommand,
    ) -> Result<(), DmCallOutcome> {
        self.recheck(Some(link))?;
        let media = self.media.take().ok_or(DmCallOutcome::Failed)?;
        self.media_stop = Some(media.stop_token().clone());
        self.send(link, command(media));
        self.winner = Some(link);
        self.winner_since.get_or_insert_with(Instant::now);
        self.connected = Some(Instant::now());
        self.update(|view| {
            view.phase = DmCallPhase::InCall;
            view.connected_at_ms = Some(wall_ms());
        });
        Ok(())
    }

    /// Dials each of `targets` for this call; each result comes back on
    /// `dialed` with its target.
    fn dial_all(
        &mut self,
        transport: &Arc<DmCallTransport>,
        targets: Vec<RingTarget>,
        dialed: &mpsc::UnboundedSender<Dialed>,
    ) {
        self.pending_dials += targets.len();
        for target in targets {
            let started = Instant::now();
            self.dialing.insert(target.device_id(), started);
            let dial = Arc::clone(transport).dial(
                Arc::clone(&self.app),
                self.view.call_id,
                self.view.peer_account_id,
                target.clone(),
                self.view.video,
            );
            let dialed = dialed.clone();
            self.dials.push(tokio::spawn(async move {
                let _ = dialed.send(Dialed {
                    target,
                    started,
                    session: dial.await,
                });
            }));
        }
    }

    /// Takes the devices whose next dial is due.
    fn take_due_redials(&mut self) -> Vec<RingTarget> {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.redials)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.redials = later;
        due.into_iter().map(|(_, target)| target).collect()
    }

    /// Keeps only due targets that are still active devices of the peer's
    /// current authority and have no link yet.
    fn eligible_redials(
        &self,
        transport: &DmCallTransport,
        due: Vec<RingTarget>,
    ) -> Vec<RingTarget> {
        if due.is_empty() {
            return Vec::new();
        }
        let Ok(current) = transport.targets(&self.app, self.view.peer_account_id) else {
            return Vec::new();
        };
        due.into_iter()
            .filter_map(|target| {
                if self.linked_targets.contains(&target.device_id()) {
                    return None;
                }
                current
                    .iter()
                    .find(|current| current.same_device(&target))
                    .cloned()
            })
            .collect()
    }

    async fn run_outgoing(
        mut self,
        transport: Arc<DmCallTransport>,
        targets: Vec<RingTarget>,
        mut commands: mpsc::UnboundedReceiver<CallCommand>,
    ) {
        if let Err(outcome) = self.recheck(None) {
            self.finish(outcome);
            return;
        }
        let (dialed_sender, mut dialed) = mpsc::unbounded_channel();
        let deadline = Instant::now() + DM_CALL_RING_TIMEOUT;
        let has_devices = !targets.is_empty();
        let late_transport = Arc::downgrade(&transport);
        self.late_transport = Some(late_transport.clone());
        self.dial_all(&transport, targets, &dialed_sender);
        let mut offer = has_devices
            .then(|| transport.wake_offer(&self.app, self.view.peer_account_id))
            .flatten();
        // Only the dials hold the transport from here on; a redial finds it
        // gone once the network detached.
        let transport = late_transport;
        let outcome = loop {
            if self.winner.is_some()
                && let Some(offer) = offer.take()
            {
                offer.withdraw(&self.app);
            }
            if self.winner.is_none() && self.pending_dials == 0 && self.links.is_empty() {
                if self.lost_ring_authority {
                    self.end_reason = Some(DmCallEndReason::AuthorityChanged);
                }
                if self.busy {
                    break DmCallOutcome::Busy;
                }
                if self.rang {
                    break DmCallOutcome::NoAnswer;
                }
                if self.cooling {
                    break DmCallOutcome::DeclinedTryLater;
                }
                if self.peer_lacks_protocol {
                    self.end_reason
                        .get_or_insert(DmCallEndReason::PeerNeedsUpdate);
                    break DmCallOutcome::Unavailable;
                }
                // #8: an unreached device keeps the call calling until the
                // ring ends; with none to dial again it ends now.
                if self.lost_ring_authority || self.redials.is_empty() {
                    break DmCallOutcome::Unavailable;
                }
            }
            let next_redial = self
                .redials
                .iter()
                .filter(|(at, _)| {
                    self.winner.is_none()
                        || self
                            .winner_since
                            .is_some_and(|winner| *at < winner + LATE_RING_NOTIFY_WINDOW)
                })
                .map(|(at, _)| *at)
                .min();
            tokio::select! {
                peer=self.peer_authority.recv(),if self.peer_authority_open=>{
                    if let Err(outcome)=self.peer_changed(peer){break outcome;}
                }
                event=self.invalidations.recv(),if self.invalidations_open=>{
                    if let Err(outcome)=self.invalidated(event){break outcome;}
                }
                dial = dialed.recv(), if self.pending_dials > 0 => {
                    if let Err(outcome)=self.recheck(None){break outcome;}
                    if let Some(dial) = dial {
                        self.dial_finished(dial);
                    } else {
                        self.pending_dials = 0;
                        self.dialing.clear();
                    }
                }
                Some((link, event)) = self.events.recv() => {
                    if let Err(outcome)=self.recheck(None){break outcome;}
                    if let Some(outcome) = self.outgoing_event(link, event) {
                        break outcome;
                    }
                }
                command = commands.recv() => match command {
                    Some(CallCommand::HangUp | CallCommand::Shutdown) | None => {
                        if let Err(outcome)=self.recheck(None){break outcome;}
                        break self.hang_up();
                    }
                    Some(CallCommand::Accept(_) | CallCommand::Decline) => {}
                },
                () = sleep_until(next_redial.unwrap_or(deadline)),
                    if next_redial.is_some() =>
                {
                    let again = self.take_due_redials();
                    match transport.upgrade() {
                        Some(transport) => {
                            let again = self.eligible_redials(&transport, again);
                            if !again.is_empty() {
                                self.dial_all(&transport, again, &dialed_sender);
                            }
                        }
                        None if self.winner.is_some() => self.redials.clear(),
                        None => break DmCallOutcome::Unavailable,
                    }
                }
                () = sleep_until(deadline), if self.winner.is_none() => {
                    self.cancel_sent = true;
                    self.signal_all(CallSignal::Cancel);
                    break if self.rang {
                        DmCallOutcome::NoAnswer
                    } else if self.cooling {
                        DmCallOutcome::DeclinedTryLater
                    } else {
                        DmCallOutcome::Unavailable
                    };
                }
            }
        };
        if let Some(offer) = offer.take() {
            offer.withdraw(&self.app);
        }
        // Queued successful dials own connections too; release them before the
        // record sink performs any filesystem work.
        drop(dialed);
        self.finish(outcome);
    }

    fn outgoing_event(&mut self, link: LinkId, event: LinkEvent) -> Option<DmCallOutcome> {
        if !self.links.contains_key(&link) {
            return None;
        }
        if self.winner == Some(link) {
            if matches!(
                event,
                LinkEvent::MediaEnded {
                    authority_changed: true,
                    ..
                }
            ) {
                self.end_reason = Some(DmCallEndReason::AuthorityChanged);
            }
            return match event {
                LinkEvent::MediaEnded { failed: true, .. } | LinkEvent::Closed => {
                    Some(DmCallOutcome::Failed)
                }
                LinkEvent::MediaEnded { failed: false, .. } => Some(DmCallOutcome::Completed),
                LinkEvent::Signal(_) => None,
            };
        }
        match event {
            LinkEvent::Signal(CallSignal::Ringing) => {
                self.ringing_links.insert(link);
                self.rang = true;
                self.update(|view| view.peer_ringing = true);
                None
            }
            LinkEvent::Signal(CallSignal::Accept) if self.winner.is_none() => {
                let winner = self.links.remove(&link)?;
                self.signal_all(CallSignal::AnsweredElsewhere);
                self.links.insert(link, winner);
                self.start_media(link, LinkCommand::Connect).err()
            }
            // US-04: refused before it rang, the callee device cools down.
            LinkEvent::Signal(CallSignal::Decline)
                if self.winner.is_none() && !self.ringing_links.contains(&link) =>
            {
                self.cooling = true;
                self.links.remove(&link);
                None
            }
            LinkEvent::Signal(CallSignal::Decline) if self.winner.is_none() => {
                self.links.remove(&link);
                self.signal_all(CallSignal::AnsweredElsewhere);
                Some(DmCallOutcome::Declined)
            }
            LinkEvent::Signal(CallSignal::Busy) => {
                self.busy = true;
                self.links.remove(&link);
                None
            }
            // A device that went away, answered late, or sent a caller's
            // signal: its ring is over.
            _ => {
                self.links.remove(&link);
                None
            }
        }
    }

    fn hang_up(&mut self) -> DmCallOutcome {
        if self.winner.is_some() {
            DmCallOutcome::Completed
        } else {
            self.cancel_sent = true;
            self.signal_all(CallSignal::Cancel);
            DmCallOutcome::Cancelled
        }
    }

    async fn run_incoming(
        mut self,
        session: RingSession,
        mut commands: mpsc::UnboundedReceiver<CallCommand>,
    ) {
        if let Err(outcome) = self.recheck(None) {
            self.finish(outcome);
            return;
        }
        let link = self.add_link(session);
        // #8: a link that gets a final signal right after its handshake (a late
        // dial after the call was answered elsewhere or cancelled) must not
        // ring, notify or leave a missed call. Wait a moment before showing it.
        let settle = sleep_until(Instant::now() + RING_SETTLE);
        tokio::pin!(settle);
        loop {
            tokio::select! {
                biased;
                event = self.events.recv() => {
                    let Some((event_link, event)) = event else {
                        self.finish_silently(None, None);
                        return;
                    };
                    if event_link != link {
                        continue;
                    }
                    if self.recheck(Some(link)).is_err() {
                        self.finish_silently(None, None);
                        return;
                    }
                    match event {
                        LinkEvent::Signal(CallSignal::AnsweredElsewhere) => {
                            self.finish_silently(
                                Some(DmCallOutcome::AnsweredElsewhere),
                                Some(RingTurnedAway::AnsweredElsewhere),
                            );
                        }
                        LinkEvent::Signal(CallSignal::Cancel) | LinkEvent::Closed => {
                            self.finish_silently(None, Some(RingTurnedAway::Cancelled));
                        }
                        _ => {
                            self.finish_silently(None, Some(RingTurnedAway::Cancelled));
                        }
                    }
                    return;
                }
                peer = self.peer_authority.recv(), if self.peer_authority_open => {
                    if self.peer_changed(peer).is_err() {
                        self.finish_silently(None, None);
                        return;
                    }
                }
                event = self.invalidations.recv(), if self.invalidations_open => {
                    if self.invalidated(event).is_err() {
                        self.finish_silently(None, None);
                        return;
                    }
                }
                command = commands.recv() => match command {
                    Some(CallCommand::Accept(_)) => {}
                    Some(CallCommand::HangUp | CallCommand::Decline | CallCommand::Shutdown) | None => {
                        self.signal_all(CallSignal::Decline);
                        self.finish_silently(None, None);
                        return;
                    }
                },
                () = &mut settle => break,
            }
        }
        self.update(|_| {});
        self.send(link, LinkCommand::Signal(CallSignal::Ringing));
        self.ringing_since = Instant::now();
        let deadline = Instant::now() + DM_CALL_RING_TIMEOUT + CALLEE_RING_GRACE;
        let outcome = loop {
            tokio::select! {
                peer=self.peer_authority.recv(),if self.peer_authority_open=>{
                    if let Err(outcome)=self.peer_changed(peer){break outcome;}
                }
                event=self.invalidations.recv(),if self.invalidations_open=>{
                    if let Err(outcome)=self.invalidated(event){break outcome;}
                }
                Some((link, event)) = self.events.recv() => {
                    if let Err(outcome)=self.recheck(Some(link)){break outcome;}
                    if let Some(outcome) = self.incoming_event(link, event) {
                        break outcome;
                    }
                }
                command = commands.recv() => {
                    if let Err(outcome)=self.recheck(Some(link)){break outcome;}
                    match (command, self.view.phase) {
                    (Some(CallCommand::Accept(media)), DmCallPhase::Ringing) => {
                        if let Err(outcome)=self.recheck(Some(link)){break outcome;}
                        self.send(link, LinkCommand::Signal(CallSignal::Accept));
                        self.media = Some(media);
                        self.update(|view| view.phase = DmCallPhase::Connecting);
                    }
                    // The caller hears the connection close.
                    (Some(CallCommand::Shutdown), DmCallPhase::Ringing) => {
                        if let Err(outcome)=self.recheck(Some(link)){break outcome;}
                        break DmCallOutcome::Missed;
                    }
                    (Some(CallCommand::Decline | CallCommand::HangUp) | None, DmCallPhase::Ringing) => {
                        self.signal_all(CallSignal::Decline);
                        self.incoming_ring_end = Some(RingEnd::Declined);
                        break DmCallOutcome::Declined;
                    }
                    (
                        Some(CallCommand::HangUp | CallCommand::Shutdown) | None,
                        DmCallPhase::Connecting,
                    ) => {
                        break DmCallOutcome::Cancelled;
                    }
                    (
                        Some(CallCommand::HangUp | CallCommand::Shutdown) | None,
                        DmCallPhase::InCall,
                    ) => {
                        break DmCallOutcome::Completed;
                    }
                    (Some(CallCommand::Accept(_) | CallCommand::Decline), _) => {}
                }},
                () = sleep_until(deadline), if self.winner.is_none() => {
                    break if matches!(self.view.phase, DmCallPhase::Ringing) {
                        self.incoming_ring_end = Some(RingEnd::Missed);
                        DmCallOutcome::Missed
                    } else {
                        DmCallOutcome::Failed
                    };
                }
            }
        };
        self.finish(outcome);
    }

    fn incoming_event(&mut self, link: LinkId, event: LinkEvent) -> Option<DmCallOutcome> {
        if !self.links.contains_key(&link) {
            return None;
        }
        let connecting = matches!(self.view.phase, DmCallPhase::Connecting);
        match event {
            LinkEvent::Signal(CallSignal::Connect) if connecting && self.winner.is_none() => {
                self.start_media(link, LinkCommand::Media).err()
            }
            LinkEvent::Signal(CallSignal::Cancel) => {
                if matches!(self.view.phase, DmCallPhase::Ringing) {
                    self.incoming_ring_end = Some(self.caller_ended_ring());
                }
                Some(DmCallOutcome::Missed)
            }
            LinkEvent::Signal(CallSignal::AnsweredElsewhere) => {
                Some(DmCallOutcome::AnsweredElsewhere)
            }
            LinkEvent::MediaEnded {
                failed,
                authority_changed,
            } if self.winner == Some(link) => {
                if authority_changed {
                    self.end_reason = Some(DmCallEndReason::AuthorityChanged);
                }
                Some(if failed {
                    DmCallOutcome::Failed
                } else {
                    DmCallOutcome::Completed
                })
            }
            // The caller vanished, or sent what a caller never sends.
            _ => Some(match self.view.phase {
                DmCallPhase::Ringing => {
                    self.incoming_ring_end = Some(RingEnd::CallerCancelled);
                    DmCallOutcome::Missed
                }
                DmCallPhase::Connecting => DmCallOutcome::Failed,
                DmCallPhase::InCall => DmCallOutcome::Completed,
            }),
        }
    }

    /// US-04: how a caller's `CANCEL` ended this ring: unanswered when it
    /// came at the caller's ring timeout, else cancelled by the caller. The
    /// two are told apart by how long this device rang, so a device dialed
    /// late in the ring reads that timeout as a cancel (the lenient side).
    fn caller_ended_ring(&self) -> RingEnd {
        if self.ringing_since.elapsed() + CALLER_TIMEOUT_TOLERANCE >= DM_CALL_RING_TIMEOUT {
            RingEnd::Missed
        } else {
            RingEnd::CallerCancelled
        }
    }

    fn stop_local(&mut self) {
        for dial in self.dials.drain(..) {
            dial.abort();
        }
        if let Some(stop) = self.media_stop.take() {
            stop.cancel();
        }
        self.media = None;
        self.links.clear();
    }

    fn record(&self, outcome: DmCallOutcome) -> DmCallRecord {
        DmCallRecord {
            owner: self.view.owner,
            end_reason: self.end_reason,
            call_id: self.view.call_id,
            peer_account_id: self.view.peer_account_id,
            video: self.view.video,
            direction: self.view.direction,
            outcome,
            started_at_ms: self.view.started_at_ms,
            connected_at_ms: self.view.connected_at_ms,
            ended_at_ms: wall_ms(),
            duration_ms: self.connected.map_or(0, |connected| {
                u64::try_from(connected.elapsed().as_millis()).unwrap_or(u64::MAX)
            }),
        }
    }

    fn publish_declined_holds(&self) {
        // F4: a decline holds on this account's other devices too, by this
        // device's signed ring-holds record; the caller is never trusted for it.
        if self.incoming_ring_end == Some(RingEnd::Declined) {
            let transport = self
                .app
                .dm_calls
                .state()
                .transport
                .as_ref()
                .map(|(_, transport)| Arc::clone(transport));
            if let Some(transport) = transport {
                transport.publish_ring_holds(&self.app, self.app.dm_calls.ring_holds_record());
            }
        }
    }

    /// Ends a call whose view never showed here: no view change and no wake.
    /// `outcome` writes its record; `None` leaves none (a late link that only
    /// heard the call was already cancelled).
    fn finish_silently(
        mut self,
        outcome: Option<DmCallOutcome>,
        turned_away: Option<RingTurnedAway>,
    ) {
        self.stop_local();
        if let Some(outcome) = outcome {
            let record = self.record(outcome);
            tracing::debug!(?outcome, "dm call: ended");
            self.app
                .dm_calls
                .settle_cooldown(self.view, outcome, self.incoming_ring_end);
            self.app.dm_calls.discard_unpublished(self.view.call_id);
            self.app.dm_calls.record(record);
        } else {
            self.app.dm_calls.discard_unpublished(self.view.call_id);
        }
        if let Some(reason) = turned_away {
            self.app.dm_calls.note_turned_away(reason);
        }
    }

    fn late_plan(&self) -> Option<LateRings> {
        if self.view.direction != DmCallDirection::Outgoing {
            return None;
        }
        let signal = if self.winner.is_some() {
            CallSignal::AnsweredElsewhere
        } else if self.cancel_sent {
            CallSignal::Cancel
        } else {
            return None;
        };
        let transport = self.late_transport.clone()?;
        let now = Instant::now();
        let mut schedule: BTreeMap<DeviceId, Instant> = BTreeMap::new();
        for (at, target) in &self.redials {
            let device = target.device_id();
            if !self.linked_targets.contains(&device) {
                schedule.entry(device).or_insert(*at);
            }
        }
        for (device, started) in &self.dialing {
            if !self.linked_targets.contains(device) {
                let at = (*started + REDIAL_PAUSE).max(now + REDIAL_PAUSE);
                schedule.entry(*device).or_insert(at);
            }
        }
        if schedule.is_empty() {
            return None;
        }
        Some(LateRings {
            transport,
            linked: self.linked_targets.clone(),
            schedule: schedule
                .into_iter()
                .map(|(device, at)| (at, device))
                .collect(),
            call_id: self.view.call_id,
            peer_account_id: self.view.peer_account_id,
            video: self.view.video,
            signal,
        })
    }

    /// Ends the call: its media and rings stop, and its record goes out.
    fn finish(mut self, outcome: DmCallOutcome) {
        self.stop_local();
        let record = self.record(outcome);
        tracing::debug!(?outcome, "dm call: ended");
        self.app
            .dm_calls
            .settle_cooldown(self.view, outcome, self.incoming_ring_end);
        self.publish_declined_holds();
        let late = self.late_plan();
        self.app.dm_calls.end(self.view.call_id, record);
        if let Some(late) = late {
            spawn_late_ring_notifier(Arc::clone(&self.app), late);
        }
    }
}

/// What an ended outgoing call still has to tell callee devices without a
/// link, if anything (#8).
struct LateRings {
    transport: Weak<DmCallTransport>,
    linked: BTreeSet<DeviceId>,
    schedule: Vec<(Instant, DeviceId)>,
    call_id: DmCallId,
    peer_account_id: AccountId,
    video: bool,
    signal: CallSignal,
}

fn spawn_late_ring_notifier(app: Arc<HubApp>, late: LateRings) {
    tokio::spawn(async move {
        run_late_ring_notifier(app, late).await;
    });
}

/// Keeps dialling the callee devices that never got a link, with the same
/// pauses as the ring, for at most [`LATE_RING_NOTIFY_WINDOW`], and answers
/// each late link with the call's end (`AnsweredElsewhere` after a winner,
/// `Cancel` after a caller's hangup or the ring's end). It holds neither the
/// caller's screen, slot nor record, and never dials a withdrawn device.
async fn run_late_ring_notifier(app: Arc<HubApp>, late: LateRings) {
    let LateRings {
        transport,
        linked,
        schedule,
        call_id,
        peer_account_id,
        video,
        signal,
    } = late;
    let deadline = Instant::now() + LATE_RING_NOTIFY_WINDOW;
    let (sender, mut results) = mpsc::unbounded_channel();
    let mut handles: Vec<JoinHandle<()>> = Vec::new();
    let mut schedule: Vec<(Instant, DeviceId)> = schedule
        .into_iter()
        .filter(|(at, device)| *at < deadline && !linked.contains(device))
        .collect();
    let mut pending = 0_usize;
    loop {
        schedule.retain(|(at, _)| *at < deadline);
        if pending == 0 && schedule.is_empty() {
            break;
        }
        let next = schedule.iter().map(|(at, _)| *at).min();
        let wake = next.map_or(deadline, |at| at.min(deadline));
        tokio::select! {
            biased;
            result = results.recv(), if pending > 0 => {
                let Some((device, started, result)): Option<(DeviceId, Instant, _)> = result
                else {
                    pending = 0;
                    continue;
                };
                pending -= 1;
                match result {
                    Ok(session) => link::answer(session, signal),
                    Err(RingDialFailure::PeerLacksProtocol) => {}
                    Err(RingDialFailure::Unreachable) => {
                        let at = (started + REDIAL_UNREACHED)
                            .max(Instant::now() + REDIAL_PAUSE);
                        if at < deadline && !linked.contains(&device) {
                            schedule.push((at, device));
                        }
                    }
                    Err(RingDialFailure::Refused) => {
                        let at = (started + REDIAL_REFUSED)
                            .max(Instant::now() + REDIAL_PAUSE);
                        if at < deadline && !linked.contains(&device) {
                            schedule.push((at, device));
                        }
                    }
                }
            }
            () = sleep_until(wake) => {
                if Instant::now() >= deadline {
                    break;
                }
                let now = Instant::now();
                let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut schedule)
                    .into_iter()
                    .partition(|(at, _)| *at <= now);
                schedule = later;
                if due.is_empty() {
                    continue;
                }
                let Some(transport) = transport.upgrade() else {
                    break;
                };
                let Ok(current) = transport.targets(&app, peer_account_id) else {
                    schedule.clear();
                    continue;
                };
                schedule.retain(|(_, device)| {
                    current.iter().any(|target| target.device_id() == *device)
                });
                for (_, device) in due {
                    if linked.contains(&device) {
                        continue;
                    }
                    let Some(target) = current
                        .iter()
                        .find(|target| target.device_id() == device)
                        .cloned()
                    else {
                        continue;
                    };
                    let transport = Arc::clone(&transport);
                    let app = Arc::clone(&app);
                    let sender = sender.clone();
                    let started = Instant::now();
                    pending += 1;
                    handles.push(tokio::spawn(async move {
                        let session =
                            transport.dial(app, call_id, peer_account_id, target, video).await;
                        let _ = sender.send((device, started, session));
                    }));
                }
            }
        }
    }
    for handle in handles {
        handle.abort();
    }
}

fn fresh_call_id() -> Result<DmCallId, DmCallError> {
    let mut bytes = [0_u8; 16];
    OsEntropy
        .fill(&mut bytes)
        .map_err(|_| DmCallError::Unavailable)?;
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(DmCallError::Unavailable);
    }
    Ok(AudioSessionId::from_bytes(bytes))
}

/// Now in Unix milliseconds, for what a call shows; 0 without a clock.
fn wall_ms() -> u64 {
    hub_core::time::unix_now_ms_saturating()
}
