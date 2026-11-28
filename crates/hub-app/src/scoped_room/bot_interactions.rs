//! Bot interactions over the member session (docs/design/bot-accounts.md, "Interactions" and
//! "Yapp host calls"; the binding security spec in
//! internal notes).
//!
//! **Caller side.** A member presses a button or chooses from a select menu of a bot's message,
//! or a Yapp calls the bot that deployed it. The member's device checks what it can (the author
//! is a bot, the component is there and enabled, the values are the menu's, the method is well
//! formed, the params are canonical), signs one `BotInteraction` with a random 128-bit call id
//! and its clock, and sends it only to the bot's device, over the authenticated session it
//! holds with the bot in that Space (dialing one when it holds none). At most
//! [`OUTSTANDING_PER_TARGET`] calls wait per message or instance; a reply is taken only for a
//! call that waits, from the bot it went to, of the kind it asked, within
//! [`BOT_INTERACTION_TIMEOUT_MS`]; past that the call ends as `timeout` (the UI's "<bot> didn't
//! respond"). Replies are rate capped per bot.
//!
//! **Bot side.** Every check runs below the bot's script, cheapest first, and refuses before
//! any script work:
//!
//! 1. the local account declares itself automated; the frame names this bot and this Space;
//!    its sender is the session's authenticated peer account and device;
//! 2. its signed time is within [`BOT_INTERACTION_SKEW_MS`] of this clock, and its call id
//!    is new from that sender (a bounded replay cache, never larger than the global rate
//!    admits in two windows);
//! 3. three token buckets: per caller per message or instance, per caller across the bot, and
//!    per bot;
//! 4. the device signature against the sender's current account authority;
//! 5. the sender is a current member who reads the channel, not banned; one in timeout is
//!    refused `forbidden`;
//! 6. confused deputy: a component interaction names a message this bot authored in that
//!    channel whose shown revision holds that enabled component (and values of its menu); a
//!    Yapp call names a message this bot authored that starts that instance;
//! 7. the declared surface: a custom id starts with a declared prefix, a method is declared
//!    for the instance (`unknown_method` otherwise), its role rule holds for the sender's
//!    verified roles (`forbidden`), its params decode canonically and match its optional spec
//!    (`invalid_params`, with no detail);
//! 8. a bounded queue of calls waiting for the script (`host_unavailable` past it, or with no
//!    script listening).
//!
//! Only then does the script see a [`BotInteractionEvent`] carrying the verified sender, its
//! roles, the channel, the instance and the call id. It answers once with [`BotReplyAnswer`]
//! within [`BOT_INTERACTION_TIMEOUT_MS`] (the host answers `timeout` past it), on the session the
//! call came in on: an encrypted point-to-point stream to the caller's device, so the reply is
//! sealed to it. Nothing of a call or its reply is gossiped or stored. Refusals are counted per
//! reason, content-free ([`BotHostStatus`]); a non-member's, a non-reader's or a forged frame is
//! dropped without an answer.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use hub_core::{
    bot_host_value::{HostValue, HostValueError},
    bot_interaction::{
        BOT_INTERACTION_SKEW_MS, BotCallId, BotEphemeral, BotEphemeralExt, BotInteraction,
        BotInteractionReply, BotInteractionTarget, BotInteractionUnsigned, BotReplyBody,
        BotReplyError, YAPP_PARAMS_BYTES, YAPP_RESULT_BYTES, valid_yapp_method,
    },
    bot_messages::{BotEmbeds, InteractiveComponent, interactive_component},
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::OpaqueExtensions,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    webxdc::WebxdcInstanceId,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, WebxdcAddressKey};
use tokio::sync::{broadcast, oneshot};

use crate::HubApp;

use super::{
    ScopedRoomError, ScopedRoomUseCases, governance,
    member_moderation::timed_out_until,
    member_profiles,
    projection::MessageBodyRead,
    sync::{WeakWriterQueue, WriterQueue},
    voice_presence::presence_now_ms,
};

/// How long a caller waits for a reply, and a bot's script has to answer.
pub const BOT_INTERACTION_TIMEOUT_MS: u64 = 5_000;
/// The most calls that wait for replies per message or instance on the caller's device.
pub const OUTSTANDING_PER_TARGET: usize = 16;
/// The most calls waiting for the bot's script at once.
pub const BOT_HOST_QUEUE: usize = 256;
/// How many events wait for a slow script before the oldest are lost to it.
const EVENT_CAPACITY: usize = 256;

/// A token bucket's rate per second and burst.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BotRate {
    pub per_second: f64,
    pub burst: f64,
}

/// Per caller per message: a press about once a second, a small burst.
pub const COMPONENT_RATE: BotRate = BotRate {
    per_second: 1.0,
    burst: 3.0,
};
/// Per caller per Yapp instance.
pub const YAPP_CALL_RATE: BotRate = BotRate {
    per_second: 5.0,
    burst: 10.0,
};
/// Per caller across the bot.
pub const CALLER_RATE: BotRate = BotRate {
    per_second: 10.0,
    burst: 20.0,
};
/// Per bot, every caller together: the default.
pub const BOT_GLOBAL_RATE: BotRate = BotRate {
    per_second: 200.0,
    burst: 400.0,
};
/// Replies a caller takes per bot.
const REPLY_RATE: BotRate = BotRate {
    per_second: 20.0,
    burst: 40.0,
};
/// The most buckets one level keeps; idle (full) ones are pruned first.
const BUCKETS: usize = 8_192;
/// The replay cache's hard bound: above what the global rate admits in its window.
const REPLAY_ENTRIES: usize = 65_536;

/// One token bucket.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    at_ms: u64,
}

impl Bucket {
    fn full(rate: BotRate, now_ms: u64) -> Self {
        Self {
            tokens: rate.burst,
            at_ms: now_ms,
        }
    }

    fn refill(&mut self, rate: BotRate, now_ms: u64) {
        let elapsed = now_ms.saturating_sub(self.at_ms) as f64 / 1_000.0;
        self.tokens = (self.tokens + elapsed * rate.per_second).min(rate.burst);
        self.at_ms = now_ms.max(self.at_ms);
    }

    fn take(&mut self, rate: BotRate, now_ms: u64) -> bool {
        self.refill(rate, now_ms);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Buckets keyed by `K`, bounded to [`BUCKETS`].
struct Buckets<K> {
    rate: BotRate,
    buckets: HashMap<K, Bucket>,
}

impl<K: std::hash::Hash + Eq + Clone> Buckets<K> {
    fn new(rate: BotRate) -> Self {
        Self {
            rate,
            buckets: HashMap::new(),
        }
    }

    /// Whether `key` may act now; refused, too, when the level is full of active buckets.
    fn admits(&self, key: &K, now_ms: u64) -> bool {
        match self.buckets.get(key) {
            Some(bucket) => {
                let mut bucket = *bucket;
                bucket.refill(self.rate, now_ms);
                bucket.tokens >= 1.0
            }
            None => self.buckets.len() < BUCKETS || self.prunable(now_ms),
        }
    }

    fn prunable(&self, now_ms: u64) -> bool {
        self.buckets.values().any(|bucket| {
            let mut bucket = *bucket;
            bucket.refill(self.rate, now_ms);
            bucket.tokens >= self.rate.burst
        })
    }

    fn take(&mut self, key: &K, now_ms: u64) -> bool {
        if !self.buckets.contains_key(key) && self.buckets.len() >= BUCKETS {
            let rate = self.rate;
            self.buckets.retain(|_, bucket| {
                bucket.refill(rate, now_ms);
                bucket.tokens < rate.burst
            });
            if self.buckets.len() >= BUCKETS {
                return false;
            }
        }
        let rate = self.rate;
        self.buckets
            .entry(key.clone())
            .or_insert_with(|| Bucket::full(rate, now_ms))
            .take(rate, now_ms)
    }
}

/// What a bot accepts: custom id prefixes of its components and methods per Yapp instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BotHostDeclarations {
    /// A component interaction whose custom id starts with none of these is `unknown_method`.
    pub custom_id_prefixes: Vec<String>,
    /// The methods each instance this bot deployed answers.
    pub yapp_methods: BTreeMap<WebxdcInstanceId, BTreeMap<String, YappMethodRule>>,
}

/// One declared Yapp method.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YappMethodRule {
    /// The roles any one of which the caller holds; empty for every reader.
    pub roles: Vec<RoomOperationId>,
    /// The params' shape, when declared.
    pub params: Option<YappParamSpec>,
    /// The least time between two calls of one caller to this method of one instance; 0 for
    /// none. A sooner call is `rate_limited` (claim and balance spam).
    pub cooldown_ms: u64,
}

/// The shape a method's params must have: a map whose named keys have these kinds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YappParamSpec {
    /// Each key, its kind and whether it must be present.
    pub fields: BTreeMap<String, (HostValueKind, bool)>,
    /// Whether keys the spec does not name are allowed.
    pub allow_other_keys: bool,
}

/// A host value's kind, for a [`YappParamSpec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostValueKind {
    Null,
    Bool,
    Integer,
    /// An integer or a float.
    Number,
    String,
    List,
    Map,
    Any,
}

impl HostValueKind {
    fn admits(self, value: &HostValue) -> bool {
        matches!(
            (self, value),
            (Self::Any, _)
                | (Self::Null, HostValue::Null)
                | (Self::Bool, HostValue::Bool(_))
                | (Self::Integer, HostValue::Integer(_))
                | (Self::Number, HostValue::Integer(_) | HostValue::Float(_))
                | (Self::String, HostValue::String(_))
                | (Self::List, HostValue::List(_))
                | (Self::Map, HostValue::Map(_))
        )
    }
}

impl YappParamSpec {
    fn admits(&self, params: &HostValue) -> bool {
        let HostValue::Map(entries) = params else {
            return false;
        };
        let present: BTreeMap<&str, &HostValue> = entries
            .iter()
            .map(|(key, value)| (key.as_str(), value))
            .collect();
        self.fields.iter().all(|(key, (kind, required))| {
            present
                .get(key.as_str())
                .map_or(!required, |value| kind.admits(value))
        }) && (self.allow_other_keys || present.keys().all(|key| self.fields.contains_key(*key)))
    }
}

/// One call the bot's script handles: everything verified below it.
#[derive(Clone, Debug, PartialEq)]
pub struct BotInteractionEvent {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub call_id: BotCallId,
    /// The caller, as its device signature and the session authenticated it.
    pub sender: AccountId,
    pub sender_device: DeviceId,
    /// The caller's roles in the Space, from governance.
    pub roles: Vec<RoomOperationId>,
    pub kind: BotInteractionEventKind,
}

/// What the caller did.
#[derive(Clone, Debug, PartialEq)]
pub enum BotInteractionEventKind {
    /// Pressed a button (`values` empty) or chose from a select menu of `message`.
    Component {
        message: RoomOperationId,
        custom_id: String,
        values: Vec<String>,
    },
    /// Called `method` of the instance `message` starts.
    YappCall {
        message: RoomOperationId,
        instance: WebxdcInstanceId,
        /// The caller's address in this instance, the same keyed address the page reads as
        /// `webxdc.selfAddr` and on every update's `yappers.sender.addr`.
        sender_addr: String,
        method: String,
        params: HostValue,
    },
}

/// How a bot's script answers one call.
#[derive(Clone, Debug, PartialEq)]
pub enum BotReplyAnswer {
    /// Taken; it answers, if at all, through an edit or a reply.
    Ack,
    /// A message only the caller sees.
    Ephemeral {
        text: Option<String>,
        embeds: BotEmbeds,
    },
    /// A Yapp call's result.
    YappResult(HostValue),
    Error(BotReplyError),
}

/// What a caller's interaction came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotInteractionOutcome {
    Ack,
    Ephemeral(BotEphemeral),
    /// A Yapp call's result: canonical host value bytes.
    YappResult(Vec<u8>),
    Failed(BotReplyError),
}

/// The bot host's counters, content-free.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotHostStatus {
    pub received: u64,
    pub delivered: u64,
    pub replied: u64,
    pub timed_out: u64,
    /// Refusals by reason.
    pub refused: BTreeMap<&'static str, u64>,
    /// Per declared Yapp method: its calls, refusals and rate limits.
    pub methods: BTreeMap<String, BotMethodCounts>,
}

/// One declared method's counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BotMethodCounts {
    pub calls: u64,
    pub refused: u64,
    pub rate_limited: u64,
}

/// A call the script holds, until it answers or its timer ends it.
struct HeldCall {
    queue: WeakWriterQueue,
    yapp: bool,
}

/// A held call's key: two callers may pick the same call id; each holds its own call.
type HeldKey = (RoomId, AccountId, BotCallId);

/// A call the caller's device waits on.
struct Outstanding {
    room_id: RoomId,
    bot: AccountId,
    target: OutstandingTarget,
    until_ms: u64,
    waiter: oneshot::Sender<BotInteractionOutcome>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum OutstandingTarget {
    Message(RoomOperationId),
    Instance(WebxdcInstanceId),
}

/// An interaction waiting for a session with its bot.
struct HeldSend {
    room_id: RoomId,
    bot: AccountId,
    frame: RoomScopedFrame,
    until_ms: u64,
}

/// The rate key of one call: the caller and the message or instance.
type TargetKey = (AccountId, [u8; 32]);

struct BotHost {
    declarations: BotHostDeclarations,
    per_target: Buckets<TargetKey>,
    yapp_per_target: Buckets<TargetKey>,
    per_caller: Buckets<AccountId>,
    global: Bucket,
    global_rate: BotRate,
    replay: BTreeMap<(AccountId, BotCallId), u64>,
    replay_order: VecDeque<(u64, AccountId, BotCallId)>,
    held: HashMap<HeldKey, HeldCall>,
    /// Each caller's last call of a method with a cooldown, per instance.
    cooldowns: HashMap<(AccountId, WebxdcInstanceId, String), u64>,
    status: BotHostStatus,
}

impl BotHost {
    fn new() -> Self {
        Self {
            declarations: BotHostDeclarations::default(),
            per_target: Buckets::new(COMPONENT_RATE),
            yapp_per_target: Buckets::new(YAPP_CALL_RATE),
            per_caller: Buckets::new(CALLER_RATE),
            global: Bucket::full(BOT_GLOBAL_RATE, 0),
            global_rate: BOT_GLOBAL_RATE,
            replay: BTreeMap::new(),
            replay_order: VecDeque::new(),
            held: HashMap::new(),
            cooldowns: HashMap::new(),
            status: BotHostStatus::default(),
        }
    }

    fn refuse(&mut self, reason: &'static str) {
        *self.status.refused.entry(reason).or_default() += 1;
    }

    fn forget_replays(&mut self, now_ms: u64) {
        while let Some((until, caller, call)) = self.replay_order.front().copied() {
            if until > now_ms {
                break;
            }
            self.replay_order.pop_front();
            self.replay.remove(&(caller, call));
        }
    }
}

/// Bot interactions on this device: both sides (see the module doc). Held by the registry, in
/// memory only.
pub(super) struct ScopedBotInteractions {
    host: Mutex<BotHost>,
    events: broadcast::Sender<BotInteractionEvent>,
    outstanding: Mutex<HashMap<BotCallId, Outstanding>>,
    replies: Mutex<Buckets<AccountId>>,
    /// The caller's own pace per message and per instance, before anything is signed or sent.
    calls: Mutex<CallerBuckets>,
    held_sends: Mutex<Vec<HeldSend>>,
}

/// The caller's own buckets: a press per message, a call per instance.
struct CallerBuckets {
    components: Buckets<OutstandingTarget>,
    yapps: Buckets<OutstandingTarget>,
}

impl CallerBuckets {
    fn take(&mut self, target: OutstandingTarget, now_ms: u64) -> bool {
        match target {
            OutstandingTarget::Message(_) => self.components.take(&target, now_ms),
            OutstandingTarget::Instance(_) => self.yapps.take(&target, now_ms),
        }
    }
}

impl Default for ScopedBotInteractions {
    fn default() -> Self {
        Self {
            host: Mutex::new(BotHost::new()),
            events: broadcast::channel(EVENT_CAPACITY).0,
            outstanding: Mutex::default(),
            replies: Mutex::new(Buckets::new(REPLY_RATE)),
            calls: Mutex::new(CallerBuckets {
                components: Buckets::new(COMPONENT_RATE),
                yapps: Buckets::new(YAPP_CALL_RATE),
            }),
            held_sends: Mutex::default(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScopedBotInteractions {
    fn host(&self) -> MutexGuard<'_, BotHost> {
        lock(&self.host)
    }

    /// The held interactions for `bot` in `room_id` still in time, taken.
    fn take_held_sends(
        &self,
        room_id: RoomId,
        bot: AccountId,
        now_ms: u64,
    ) -> Vec<RoomScopedFrame> {
        let mut held = lock(&self.held_sends);
        let mut taken = Vec::new();
        held.retain(|send| {
            if send.until_ms <= now_ms {
                return false;
            }
            if send.room_id == room_id && send.bot == bot {
                taken.push(send.frame.clone());
                return false;
            }
            true
        });
        taken
    }

    /// Holds `frame` until a session with `bot` starts; whether it is the first waiting for that
    /// bot, so the caller asks for one introduction, not one per call.
    fn hold_send(
        &self,
        room_id: RoomId,
        bot: AccountId,
        frame: RoomScopedFrame,
        now_ms: u64,
    ) -> bool {
        let mut held = lock(&self.held_sends);
        held.retain(|send| send.until_ms > now_ms);
        if held.len() >= BOT_HOST_QUEUE {
            held.remove(0);
        }
        let first = !held
            .iter()
            .any(|send| send.room_id == room_id && send.bot == bot);
        held.push(HeldSend {
            room_id,
            bot,
            frame,
            until_ms: now_ms + BOT_INTERACTION_TIMEOUT_MS,
        });
        first
    }

    /// Ends every call waiting past its time as `timeout`.
    fn expire_outstanding(&self, now_ms: u64) {
        let mut outstanding = lock(&self.outstanding);
        let expired: Vec<BotCallId> = outstanding
            .iter()
            .filter(|(_, call)| call.until_ms <= now_ms)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            if let Some(call) = outstanding.remove(&id) {
                let _ = call
                    .waiter
                    .send(BotInteractionOutcome::Failed(BotReplyError::TIMEOUT));
            }
        }
    }
}

/// A session with `peer` in `room_id` started: the interactions waiting for it go out.
pub(super) fn session_started(app: &HubApp, room_id: RoomId, peer: AccountId, queue: &WriterQueue) {
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    for frame in app
        .scoped_room_runtime
        .bot_interactions()
        .take_held_sends(room_id, peer, now_ms)
    {
        if let Err(error) = queue.enqueue_required(frame) {
            tracing::debug!(?error, "bot interaction: a held interaction did not encode");
        }
    }
}

fn reply_frame(call_id: BotCallId, body: BotReplyBody) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::BotInteractionReply(BotInteractionReply {
            version: WireVersion::new(),
            call_id,
            body,
            ext: OpaqueExtensions::default(),
        }),
    }
}

fn send_reply(queue: &WriterQueue, call_id: BotCallId, body: BotReplyBody) {
    if let Err(error) = queue.enqueue_required(reply_frame(call_id, body)) {
        tracing::debug!(?error, "bot interaction: a reply did not encode");
    }
}

/// The session the interaction came in on: its room, its authenticated peer and device, and
/// its queue.
pub(super) struct InteractionSession<'a> {
    pub(super) room_id: RoomId,
    pub(super) peer: AccountId,
    pub(super) peer_device: (DeviceId, u32),
    pub(super) queue: &'a WriterQueue,
    pub(super) device: &'a DeviceKeyBundle,
}

/// Why a frame is refused, and whether the caller hears it.
enum Refusal {
    /// Dropped without an answer: forged, misdirected, a non-member or a non-reader.
    Silent(&'static str),
    /// Answered with the code.
    Answer(&'static str, BotReplyError),
}

/// Ends the held call `key` as `timeout` once the script's time is up, whatever else arrives:
/// the caller hears the bot's own `timeout` without waiting for more traffic.
fn expire_later(app: &Arc<HubApp>, key: HeldKey) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let app = Arc::clone(app);
    runtime.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(BOT_INTERACTION_TIMEOUT_MS)).await;
        let bots = app.scoped_room_runtime.bot_interactions();
        let mut host = bots.host();
        let Some(call) = host.held.remove(&key) else {
            return;
        };
        host.status.timed_out += 1;
        drop(host);
        if let Some(queue) = call.queue.upgrade() {
            send_reply(&queue, key.2, BotReplyBody::Error(BotReplyError::TIMEOUT));
        }
    });
}

/// Takes the peer's `BotInteraction` (see the module doc's "Bot side").
pub(super) fn received(
    app: &Arc<HubApp>,
    session: &InteractionSession<'_>,
    interaction: BotInteraction,
) {
    let bots = app.scoped_room_runtime.bot_interactions();
    let call_id = interaction.unsigned.call_id;
    let key = (
        session.room_id,
        interaction.unsigned.sender_account_id,
        call_id,
    );
    let admitted = admit(app, session, &interaction);
    count_method(bots, &interaction, &admitted);
    match admitted {
        Ok(event) => {
            let delivered = bots.events.send(event).is_ok();
            let mut host = bots.host();
            if delivered {
                host.status.delivered += 1;
                drop(host);
                expire_later(app, key);
            } else {
                // The script stopped listening between the check and the send.
                host.held.remove(&key);
                host.refuse("no_script");
                drop(host);
                send_reply(
                    session.queue,
                    call_id,
                    BotReplyBody::Error(BotReplyError::HOST_UNAVAILABLE),
                );
            }
        }
        Err(Refusal::Silent(reason)) => bots.host().refuse(reason),
        Err(Refusal::Answer(reason, code)) => {
            bots.host().refuse(reason);
            send_reply(session.queue, call_id, BotReplyBody::Error(code));
        }
    }
}

#[allow(clippy::too_many_lines)]
fn admit(
    app: &Arc<HubApp>,
    session: &InteractionSession<'_>,
    interaction: &BotInteraction,
) -> Result<BotInteractionEvent, Refusal> {
    let bots = app.scoped_room_runtime.bot_interactions();
    let body = &interaction.unsigned;
    let Some(now_ms) = presence_now_ms() else {
        return Err(Refusal::Answer("clock", BotReplyError::HOST_UNAVAILABLE));
    };
    {
        bots.host().status.received += 1;
    }
    let scoped = app.scoped_rooms();
    let local = scoped
        .local_account_id()
        .map_err(|_| Refusal::Silent("no_account"))?;
    // 1. This bot, this Space, the session's own peer and device (compared first: no read), and
    // a bot only.
    if body.bot_account_id != local
        || body.room_id != session.room_id
        || body.sender_account_id != session.peer
        || (body.sender_device_id, body.sender_device_generation) != session.peer_device
    {
        return Err(Refusal::Silent("misdirected"));
    }
    if !member_profiles::local_automated(app, local) {
        return Err(Refusal::Silent("not_a_bot"));
    }
    // 2. Fresh: the signed time in the window, the call id new from this sender.
    if body.sent_at_ms.abs_diff(now_ms) > BOT_INTERACTION_SKEW_MS {
        return Err(Refusal::Silent("stale"));
    }
    let target_key: [u8; 32] = match &body.target {
        BotInteractionTarget::Component { message, .. } => *message.as_bytes(),
        BotInteractionTarget::YappCall { instance, .. } => {
            let mut key = [0; 32];
            key[..16].copy_from_slice(instance);
            key
        }
    };
    let yapp = matches!(body.target, BotInteractionTarget::YappCall { .. });
    {
        let mut host = bots.host();
        host.forget_replays(now_ms);
        if host
            .replay
            .contains_key(&(body.sender_account_id, body.call_id))
        {
            return Err(Refusal::Silent("replay"));
        }
        // 3. Three buckets, all checked before any is spent.
        let key = (body.sender_account_id, target_key);
        let target_ok = if yapp {
            host.yapp_per_target.admits(&key, now_ms)
        } else {
            host.per_target.admits(&key, now_ms)
        };
        let global_rate = host.global_rate;
        let mut global = host.global;
        global.refill(global_rate, now_ms);
        if !target_ok
            || !host.per_caller.admits(&body.sender_account_id, now_ms)
            || global.tokens < 1.0
        {
            return Err(Refusal::Answer("rate_limited", BotReplyError::RATE_LIMITED));
        }
        if yapp {
            host.yapp_per_target.take(&key, now_ms);
        } else {
            host.per_target.take(&key, now_ms);
        }
        host.per_caller.take(&body.sender_account_id, now_ms);
        host.global.take(global_rate, now_ms);
        if host.replay.len() >= REPLAY_ENTRIES {
            return Err(Refusal::Answer(
                "replay_full",
                BotReplyError::HOST_UNAVAILABLE,
            ));
        }
        host.replay.insert(
            (body.sender_account_id, body.call_id),
            now_ms + 2 * BOT_INTERACTION_SKEW_MS,
        );
        host.replay_order.push_back((
            now_ms + 2 * BOT_INTERACTION_SKEW_MS,
            body.sender_account_id,
            body.call_id,
        ));
    }
    // 4. The device signature against the sender's current account authority.
    if !signed_by_sender(&scoped, interaction) {
        return Err(Refusal::Silent("signature"));
    }
    // 5. Standing: a current member who reads the channel, not banned; not in timeout.
    let state = governance::state(app, body.room_id).map_err(|_| Refusal::Silent("no_space"))?;
    if !state.is_member(body.sender_account_id)
        || state.is_banned(body.sender_account_id)
        || state
            .channel_access(body.sender_account_id, body.channel_id)
            .is_none()
    {
        return Err(Refusal::Silent("not_a_reader"));
    }
    if timed_out_until(&state, body.sender_account_id, now_ms).is_some() {
        return Err(Refusal::Answer("timed_out", BotReplyError::FORBIDDEN));
    }
    let roles: Vec<RoomOperationId> = state
        .member_roles(body.sender_account_id)
        .into_iter()
        .collect();
    // 6. Confused deputy and 7. the declared surface.
    let kind = match &body.target {
        BotInteractionTarget::Component {
            message,
            custom_id,
            values,
        } => {
            let declared = bots
                .host()
                .declarations
                .custom_id_prefixes
                .iter()
                .any(|prefix| custom_id.as_str().starts_with(prefix.as_str()));
            let shown = own_message_body(&scoped, session.device, body, *message, local)?;
            let components = shown
                .payload
                .ext
                .components
                .ok_or(Refusal::Silent("no_component"))?;
            let values: Vec<String> = values
                .as_slice()
                .iter()
                .map(|value| value.as_str().to_owned())
                .collect();
            if !component_admits(&components, custom_id.as_str(), &values) {
                return Err(Refusal::Silent("no_component"));
            }
            if !declared {
                return Err(Refusal::Answer(
                    "unknown_method",
                    BotReplyError::UNKNOWN_METHOD,
                ));
            }
            BotInteractionEventKind::Component {
                message: *message,
                custom_id: custom_id.as_str().to_owned(),
                values,
            }
        }
        BotInteractionTarget::YappCall {
            message,
            instance,
            method,
            params,
        } => {
            let created = own_message_create(&scoped, session.device, body, *message, local)?;
            let Some(app) = created
                .payload
                .app()
                .filter(|app| app.instance == *instance)
            else {
                return Err(Refusal::Silent("not_deployer"));
            };
            let sender_addr =
                WebxdcAddressKey::for_instance_salt(&app.salt).account_addr(body.sender_account_id);
            let rule = bots
                .host()
                .declarations
                .yapp_methods
                .get(instance)
                .and_then(|methods| methods.get(method.as_str()))
                .cloned()
                .ok_or(Refusal::Answer(
                    "unknown_method",
                    BotReplyError::UNKNOWN_METHOD,
                ))?;
            if !rule.roles.is_empty() && !rule.roles.iter().any(|role| roles.contains(role)) {
                return Err(Refusal::Answer("forbidden", BotReplyError::FORBIDDEN));
            }
            let params = HostValue::decode(params.as_slice(), YAPP_PARAMS_BYTES)
                .map_err(|_| Refusal::Answer("invalid_params", BotReplyError::INVALID_PARAMS))?;
            if rule
                .params
                .as_ref()
                .is_some_and(|spec| !spec.admits(&params))
            {
                return Err(Refusal::Answer(
                    "invalid_params",
                    BotReplyError::INVALID_PARAMS,
                ));
            }
            if rule.cooldown_ms > 0 {
                let mut host = bots.host();
                let key = (
                    body.sender_account_id,
                    *instance,
                    method.as_str().to_owned(),
                );
                if host
                    .cooldowns
                    .get(&key)
                    .is_some_and(|last| now_ms < last.saturating_add(rule.cooldown_ms))
                {
                    return Err(Refusal::Answer("cooldown", BotReplyError::RATE_LIMITED));
                }
                if host.cooldowns.len() >= BUCKETS {
                    // Forget the calls whose cooldowns are long over; a full table refuses.
                    let cooldown = rule.cooldown_ms;
                    host.cooldowns
                        .retain(|_, last| now_ms < last.saturating_add(cooldown));
                    if host.cooldowns.len() >= BUCKETS {
                        return Err(Refusal::Answer("cooldown", BotReplyError::RATE_LIMITED));
                    }
                }
                host.cooldowns.insert(key, now_ms);
            }
            BotInteractionEventKind::YappCall {
                message: *message,
                instance: *instance,
                sender_addr,
                method: method.as_str().to_owned(),
                params,
            }
        }
    };
    // 8. The bounded queue, and a script that listens.
    {
        let mut host = bots.host();
        if bots.events.receiver_count() == 0 {
            return Err(Refusal::Answer(
                "no_script",
                BotReplyError::HOST_UNAVAILABLE,
            ));
        }
        if host.held.len() >= BOT_HOST_QUEUE {
            return Err(Refusal::Answer(
                "queue_full",
                BotReplyError::HOST_UNAVAILABLE,
            ));
        }
        let key = (body.room_id, body.sender_account_id, body.call_id);
        if host.held.contains_key(&key) {
            return Err(Refusal::Silent("replay"));
        }
        host.held.insert(
            key,
            HeldCall {
                queue: session.queue.downgrade(),
                yapp,
            },
        );
    }
    Ok(BotInteractionEvent {
        room_id: body.room_id,
        channel_id: body.channel_id,
        call_id: body.call_id,
        sender: body.sender_account_id,
        sender_device: body.sender_device_id,
        roles,
        kind,
    })
}

/// Counts a call of a declared Yapp method by its outcome; an undeclared method counts only by
/// its refusal's reason, so the table never outgrows the declaration.
fn count_method(
    bots: &ScopedBotInteractions,
    interaction: &BotInteraction,
    admitted: &Result<BotInteractionEvent, Refusal>,
) {
    let BotInteractionTarget::YappCall {
        instance, method, ..
    } = &interaction.unsigned.target
    else {
        return;
    };
    let mut host = bots.host();
    let declared = host
        .declarations
        .yapp_methods
        .get(instance)
        .is_some_and(|methods| methods.contains_key(method.as_str()));
    if !declared {
        return;
    }
    let counts = host
        .status
        .methods
        .entry(method.as_str().to_owned())
        .or_default();
    match admitted {
        Ok(_) => counts.calls += 1,
        Err(Refusal::Answer("rate_limited" | "cooldown", _)) => counts.rate_limited += 1,
        Err(_) => counts.refused += 1,
    }
}

/// Whether `custom_id` names an enabled, non-link component of `components` and `values` fit
/// it: none for a button, `min` to `max` distinct options of a select menu.
fn component_admits(
    components: &hub_core::bot_messages::BotComponents,
    custom_id: &str,
    values: &[String],
) -> bool {
    match interactive_component(components, custom_id) {
        Some(InteractiveComponent::Button(_)) => values.is_empty(),
        Some(InteractiveComponent::Select(select)) => {
            let unique: BTreeSet<&str> = values.iter().map(String::as_str).collect();
            unique.len() == values.len()
                && (usize::from(select.min)..=usize::from(select.max)).contains(&values.len())
                && values.iter().all(|value| {
                    select
                        .options
                        .as_slice()
                        .iter()
                        .any(|option| option.value.as_str() == value)
                })
        }
        None => false,
    }
}

fn signed_by_sender(scoped: &ScopedRoomUseCases, interaction: &BotInteraction) -> bool {
    let body = &interaction.unsigned;
    let Ok(authority) = scoped.resolve_authority(body.room_id, body.sender_account_id) else {
        return false;
    };
    authority
        .current_manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == body.sender_device_id
                && entry.device_generation == body.sender_device_generation
        })
        .is_some_and(|entry| {
            hub_crypto::verify_bot_interaction_signature(entry.signing_public_key, interaction)
                .is_ok()
        })
}

/// The shown revision of `message`, a message the local bot authored in the interaction's
/// channel; refused silently otherwise.
fn own_message_body(
    scoped: &ScopedRoomUseCases,
    device: &DeviceKeyBundle,
    body: &BotInteractionUnsigned,
    message: RoomOperationId,
    local: AccountId,
) -> Result<hub_core::channel_message_payload::ChannelMessageBody, Refusal> {
    let resolved = scoped
        .resolve_message(body.room_id, body.channel_id, message)
        .ok()
        .flatten()
        .ok_or(Refusal::Silent("no_message"))?;
    if resolved.deleted || resolved.create.unsigned.id_body.author_account_id != local {
        return Err(Refusal::Silent("not_author"));
    }
    scoped
        .shown_message_body(device, body.room_id, body.channel_id, message)
        .ok()
        .flatten()
        .ok_or(Refusal::Silent("no_message"))
}

/// The create of `message`, a message the local bot authored in the interaction's channel.
fn own_message_create(
    scoped: &ScopedRoomUseCases,
    device: &DeviceKeyBundle,
    body: &BotInteractionUnsigned,
    message: RoomOperationId,
    local: AccountId,
) -> Result<hub_core::channel_message_payload::ChannelMessageBody, Refusal> {
    let resolved = scoped
        .resolve_message(body.room_id, body.channel_id, message)
        .ok()
        .flatten()
        .ok_or(Refusal::Silent("no_message"))?;
    if resolved.deleted || resolved.create.unsigned.id_body.author_account_id != local {
        return Err(Refusal::Silent("not_deployer"));
    }
    match scoped.open_message_body(device, body.room_id, body.channel_id, &resolved.create) {
        Ok(MessageBodyRead::Opened(created)) => Ok(*created),
        _ => Err(Refusal::Silent("no_message")),
    }
}

/// Takes the peer's `BotInteractionReply` (see the module doc's "Caller side").
pub(super) fn reply_received(
    app: &HubApp,
    room_id: RoomId,
    peer: AccountId,
    reply: BotInteractionReply,
) {
    let bots = app.scoped_room_runtime.bot_interactions();
    let Some(now_ms) = presence_now_ms() else {
        return;
    };
    bots.expire_outstanding(now_ms);
    if !lock(&bots.replies).take(&peer, now_ms) {
        return;
    }
    let mut outstanding = lock(&bots.outstanding);
    let matches = outstanding
        .get(&reply.call_id)
        .is_some_and(|call| call.room_id == room_id && call.bot == peer);
    if !matches {
        return;
    }
    let Some(call) = outstanding.remove(&reply.call_id) else {
        return;
    };
    drop(outstanding);
    let yapp = matches!(call.target, OutstandingTarget::Instance(_));
    let outcome = match reply.body {
        BotReplyBody::Error(code) => BotInteractionOutcome::Failed(code),
        BotReplyBody::YappResult(bytes) if yapp => {
            match HostValue::decode(bytes.as_slice(), YAPP_RESULT_BYTES) {
                Ok(_) => BotInteractionOutcome::YappResult(bytes.into_inner()),
                Err(_) => BotInteractionOutcome::Failed(BotReplyError::INTERNAL),
            }
        }
        BotReplyBody::Ack if !yapp => BotInteractionOutcome::Ack,
        BotReplyBody::Ephemeral(message) if !yapp => BotInteractionOutcome::Ephemeral(message),
        // A reply of another kind than the call asked.
        _ => BotInteractionOutcome::Failed(BotReplyError::INTERNAL),
    };
    let _ = call.waiter.send(outcome);
}

/// A call the caller waits on.
pub struct BotCallWaiter {
    app: Arc<HubApp>,
    call_id: BotCallId,
    receiver: oneshot::Receiver<BotInteractionOutcome>,
}

impl BotCallWaiter {
    /// The call's id.
    #[must_use]
    pub const fn call_id(&self) -> BotCallId {
        self.call_id
    }

    /// The call's outcome: its reply, or `timeout` after [`BOT_INTERACTION_TIMEOUT_MS`], when a
    /// reply is no longer taken.
    pub async fn outcome(self) -> BotInteractionOutcome {
        let outcome = tokio::time::timeout(
            std::time::Duration::from_millis(BOT_INTERACTION_TIMEOUT_MS),
            self.receiver,
        )
        .await;
        match outcome {
            Ok(Ok(outcome)) => outcome,
            _ => {
                lock(&self.app.scoped_room_runtime.bot_interactions().outstanding)
                    .remove(&self.call_id);
                BotInteractionOutcome::Failed(BotReplyError::TIMEOUT)
            }
        }
    }
}

fn random_call_id() -> Result<BotCallId, ScopedRoomError> {
    use hub_crypto::{EntropySource, OsEntropy};
    let mut call_id = [0_u8; 16];
    while call_id == [0; 16] {
        OsEntropy.fill(&mut call_id)?;
    }
    Ok(call_id)
}

impl ScopedRoomUseCases {
    /// Presses the button, or chooses `values` from the select menu, whose custom id is
    /// `custom_id` on the bot's message `message` in `channel_id` of `room_id` (see the module
    /// doc's "Caller side"). Await the waiter for the bot's answer.
    pub fn press_bot_component(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: RoomOperationId,
        custom_id: &str,
        values: &[String],
    ) -> Result<BotCallWaiter, ScopedRoomError> {
        let local = self.local_account_id()?;
        let resolved = self
            .resolve_message(room_id, channel_id, message)?
            .filter(|resolved| !resolved.deleted)
            .ok_or(ScopedRoomError::InvalidBotInteraction)?;
        let bot = resolved.create.unsigned.id_body.author_account_id;
        if bot == local || !member_profiles::member_automated(&self.app, room_id, bot, local) {
            return Err(ScopedRoomError::InvalidBotInteraction);
        }
        let components = self
            .shown_message_body(device, room_id, channel_id, message)?
            .and_then(|body| body.payload.ext.components)
            .ok_or(ScopedRoomError::InvalidBotInteraction)?;
        if !component_admits(&components, custom_id, values) {
            return Err(ScopedRoomError::InvalidBotInteraction);
        }
        let target = BotInteractionTarget::Component {
            message,
            custom_id: BoundedString::new(custom_id.to_owned())
                .map_err(|_| ScopedRoomError::InvalidBotInteraction)?,
            values: BoundedVec::new(
                values
                    .iter()
                    .map(|value| BoundedString::new(value.clone()))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| ScopedRoomError::InvalidBotInteraction)?,
            )
            .map_err(|_| ScopedRoomError::InvalidBotInteraction)?,
        };
        self.send_interaction(
            device,
            room_id,
            channel_id,
            bot,
            OutstandingTarget::Message(message),
            target,
        )
    }

    /// A Yapp's call to the bot that deployed it (see the module doc's "Caller side"): the
    /// instance `message` in `channel_id` of `room_id` starts, `method` and its canonical
    /// `params`. A deployer that is no bot refuses with [`ScopedRoomError::YappHostNotABot`];
    /// params that are no canonical host value with `invalid_params` before anything is sent.
    pub fn yapp_host_call(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: RoomOperationId,
        method: &str,
        params: &[u8],
    ) -> Result<BotCallWaiter, ScopedRoomError> {
        let local = self.local_account_id()?;
        let resolved = self
            .resolve_message(room_id, channel_id, message)?
            .filter(|resolved| !resolved.deleted)
            .ok_or(ScopedRoomError::InvalidBotInteraction)?;
        let MessageBodyRead::Opened(created) =
            self.open_message_body(device, room_id, channel_id, &resolved.create)?
        else {
            return Err(ScopedRoomError::InvalidBotInteraction);
        };
        let instance = created
            .payload
            .app()
            .map(|app| app.instance)
            .ok_or(ScopedRoomError::InvalidBotInteraction)?;
        let deployer = resolved.create.unsigned.id_body.author_account_id;
        if deployer == local
            || !member_profiles::member_automated(&self.app, room_id, deployer, local)
        {
            return Err(ScopedRoomError::YappHostNotABot);
        }
        if !valid_yapp_method(method) {
            return Err(ScopedRoomError::BotCall(BotReplyError::UNKNOWN_METHOD));
        }
        if HostValue::decode(params, YAPP_PARAMS_BYTES).is_err() {
            return Err(ScopedRoomError::BotCall(BotReplyError::INVALID_PARAMS));
        }
        let target = BotInteractionTarget::YappCall {
            message,
            instance,
            method: BoundedString::new(method.to_owned())
                .map_err(|_| ScopedRoomError::BotCall(BotReplyError::UNKNOWN_METHOD))?,
            params: BoundedBytes::new(params.to_vec())
                .map_err(|_| ScopedRoomError::BotCall(BotReplyError::INVALID_PARAMS))?,
        };
        self.send_interaction(
            device,
            room_id,
            channel_id,
            deployer,
            OutstandingTarget::Instance(instance),
            target,
        )
    }

    fn send_interaction(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bot: AccountId,
        outstanding_target: OutstandingTarget,
        target: BotInteractionTarget,
    ) -> Result<BotCallWaiter, ScopedRoomError> {
        let now_ms = presence_now_ms().ok_or(ScopedRoomError::ClockUnavailable)?;
        let local = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.is_member(bot) || state.channel_access(local, channel_id).is_none() {
            return Err(ScopedRoomError::InvalidBotInteraction);
        }
        let bots = self.app.scoped_room_runtime.bot_interactions();
        bots.expire_outstanding(now_ms);
        // The caller's own pace: a Yapp looping on host calls, or a held-down button, sends
        // nothing past it.
        if !lock(&bots.calls).take(outstanding_target, now_ms) {
            return Err(ScopedRoomError::BotCall(BotReplyError::RATE_LIMITED));
        }
        let call_id = random_call_id()?;
        let interaction = device
            .sign_bot_interaction(BotInteractionUnsigned {
                version: WireVersion::new(),
                room_id,
                channel_id,
                bot_account_id: bot,
                sender_account_id: local,
                sender_device_id: device.device_id(),
                sender_device_generation: device.generation(),
                call_id,
                sent_at_ms: now_ms,
                target,
                ext: OpaqueExtensions::default(),
            })
            .map_err(|_| ScopedRoomError::InvalidBotInteraction)?;
        let (waiter, receiver) = oneshot::channel();
        {
            let mut outstanding = lock(&bots.outstanding);
            let waiting = outstanding
                .values()
                .filter(|call| call.target == outstanding_target)
                .count();
            if waiting >= OUTSTANDING_PER_TARGET {
                return Err(ScopedRoomError::BotCall(BotReplyError::RATE_LIMITED));
            }
            outstanding.insert(
                call_id,
                Outstanding {
                    room_id,
                    bot,
                    target: outstanding_target,
                    until_ms: now_ms + BOT_INTERACTION_TIMEOUT_MS,
                    waiter,
                },
            );
        }
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::BotInteraction(interaction),
        };
        let runtime = &self.app.scoped_room_runtime;
        // One device of the bot gets it, so the script runs once.
        match runtime
            .viewing()
            .peer_queues(room_id, bot)
            .into_iter()
            .next()
        {
            Some(queue) => {
                if let Err(error) = queue.enqueue_required(frame) {
                    tracing::debug!(?error, "bot interaction: an interaction did not encode");
                }
            }
            None => {
                if bots.hold_send(room_id, bot, frame, now_ms) {
                    runtime.introductions().request(local, room_id, vec![bot]);
                }
            }
        }
        Ok(BotCallWaiter {
            app: Arc::clone(&self.app),
            call_id,
            receiver,
        })
    }

    /// Declares what this bot accepts (see the module doc's step 7); replaces the declaration
    /// before.
    pub fn declare_bot_host(&self, declarations: BotHostDeclarations) {
        self.app
            .scoped_room_runtime
            .bot_interactions()
            .host()
            .declarations = declarations;
    }

    /// The calls this bot's script handles, verified (see the module doc). While no receiver
    /// listens, every call is answered `host_unavailable`.
    #[must_use]
    pub fn bot_interaction_events(&self) -> broadcast::Receiver<BotInteractionEvent> {
        self.app
            .scoped_room_runtime
            .bot_interactions()
            .events
            .subscribe()
    }

    /// Answers `sender`'s call `call_id` in `room_id` once (the event's `room_id`, `sender` and
    /// `call_id`): an acknowledgement or an ephemeral message for a component, a result for a
    /// Yapp call, an error for either. Refused for a call that is not waiting (answered, timed
    /// out, unknown) or an answer of the wrong kind or size.
    pub fn reply_bot_interaction(
        &self,
        room_id: RoomId,
        sender: AccountId,
        call_id: BotCallId,
        answer: BotReplyAnswer,
    ) -> Result<(), ScopedRoomError> {
        let bots = self.app.scoped_room_runtime.bot_interactions();
        let mut host = bots.host();
        let Some(call) = host.held.remove(&(room_id, sender, call_id)) else {
            return Err(ScopedRoomError::BotInteractionGone);
        };
        let body = match answer {
            BotReplyAnswer::Error(code) => Ok(BotReplyBody::Error(code)),
            BotReplyAnswer::Ack if !call.yapp => Ok(BotReplyBody::Ack),
            BotReplyAnswer::Ephemeral { text, embeds } if !call.yapp => text
                .map(BoundedString::new)
                .transpose()
                .map(|text| {
                    BotReplyBody::Ephemeral(BotEphemeral {
                        text,
                        embeds,
                        ext: BotEphemeralExt::default(),
                    })
                })
                .map_err(|_| ()),
            BotReplyAnswer::YappResult(value) if call.yapp => value
                .encode(YAPP_RESULT_BYTES)
                .map_err(|_: HostValueError| ())
                .and_then(|bytes| BoundedBytes::new(bytes).map_err(|_| ()))
                .map(BotReplyBody::YappResult),
            _ => Err(()),
        };
        let body = body.and_then(|body| {
            let reply = BotInteractionReply {
                version: WireVersion::new(),
                call_id,
                body,
                ext: OpaqueExtensions::default(),
            };
            reply.validate_shape().map(|()| reply.body).map_err(|_| ())
        });
        let Ok(body) = body else {
            // The caller hears a closed error, never a malformed answer.
            if let Some(queue) = call.queue.upgrade() {
                send_reply(
                    &queue,
                    call_id,
                    BotReplyBody::Error(BotReplyError::INTERNAL),
                );
            }
            host.refuse("bad_answer");
            return Err(ScopedRoomError::InvalidBotInteraction);
        };
        host.status.replied += 1;
        drop(host);
        let queue = call
            .queue
            .upgrade()
            .ok_or(ScopedRoomError::BotInteractionGone)?;
        send_reply(&queue, call_id, body);
        Ok(())
    }

    /// The bot host's counters (see the module doc).
    #[must_use]
    pub fn bot_host_status(&self) -> BotHostStatus {
        self.app
            .scoped_room_runtime
            .bot_interactions()
            .host()
            .status
            .clone()
    }
}

#[cfg(test)]
impl ScopedBotInteractions {
    /// Sets the bot's global rate, for a test of the global cap.
    pub(super) fn set_global_rate(&self, rate: BotRate) {
        let mut host = self.host();
        host.global_rate = rate;
        host.global = Bucket::full(rate, 0);
    }

    /// How many calls the caller's device waits on.
    pub(super) fn outstanding_count(&self) -> usize {
        lock(&self.outstanding).len()
    }

    /// Sets the per-message and per-instance rates, for a test that must not race the clock.
    pub(super) fn set_target_rates(&self, component: BotRate, yapp: BotRate) {
        let mut host = self.host();
        host.per_target = Buckets::new(component);
        host.yapp_per_target = Buckets::new(yapp);
    }

    /// Refills every bucket, as if a long while went by.
    pub(super) fn refill_buckets(&self) {
        let mut host = self.host();
        host.per_target.buckets.clear();
        host.yapp_per_target.buckets.clear();
        host.per_caller.buckets.clear();
        let rate = host.global_rate;
        host.global = Bucket::full(rate, 0);
    }

    /// Sets the caller's own per-message and per-instance rates.
    pub(super) fn set_caller_rates(&self, component: BotRate, yapp: BotRate) {
        *lock(&self.calls) = CallerBuckets {
            components: Buckets::new(component),
            yapps: Buckets::new(yapp),
        };
    }

    /// Whether a second held send for `bot` would ask for another introduction.
    pub(super) fn hold_send_for_test(
        &self,
        room_id: RoomId,
        bot: AccountId,
        frame: RoomScopedFrame,
    ) -> bool {
        self.hold_send(room_id, bot, frame, presence_now_ms().unwrap_or_default())
    }
}
