//! "Add this bot" by code: the bot side of `/hub/bot-add/1`.
//!
//! The account's endpoint hands every call to this service. A preview reads
//! the local profile and the bot's policy. An add runs in this order, every
//! step fail closed:
//!
//! 1. Cheap checks on the request alone: it names this bot, it is fresh, its
//!    device signature verifies under the key it names. An embedded invite
//!    is checked here, a code after the limits and before claiming the room.
//!    Both must give a targeted invite for this bot in the named room, signed by the
//!    request's own device (`hub_app::precheck_bot_add_request`), its id was not taken
//!    before, and its add code is a live code of this bot. A forged,
//!    mismatched or replayed request never causes a join.
//! 2. The requester counts as an owner only when it is a paired owner AND
//!    the request's device is one of that owner's current devices in this
//!    account's own copy of the owner's governance. A request merely claiming
//!    an owner's account is refused, never treated as the owner's.
//! 3. The add policy (`owners` refuses everyone else) and the mode (mirror
//!    only for an owner).
//! 4. Strangers are limited per transport source and per signing key (two
//!    windows) and by how many of their joins run at once, each join cut off
//!    after 30 s; a verified owner is not limited (no caps on trusted
//!    actions) and its join has 55 s.
//! 5. The bot joins with the requester's invite in standard mode, the room
//!    pending in the host (no events to the script, nothing sent into it), and
//!    stays only once its own synced copy of the room says the requester is a
//!    current member holding the invite right and signed with a current
//!    device; otherwise it leaves the room this call joined. A proven owner's
//!    mirror starts only after that.
use crate::account::{AccountCall, BotAccount};
use crate::bot::{Bot, Origin};
use crate::control::{ControlCommand, ControlError, SpaceMode};
use hub_app::BotAddCall;
use hub_core::{
    bot_add::{
        BOT_ADD_CARD_COMMANDS, BotAddCardCommand, BotAddMode, BotAddOutcome, BotAddPolicy,
        BotAddPreviewRequest, BotAddPreviewResponse, BotAddRequest, BotAddResponse,
    },
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::OpaqueExtensions,
    ids::{AccountId, RoomId},
    wire::{Ed25519PublicKey, WireVersion},
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How long the bot waits for its copy of the room to show the requester's
/// right after it joined.
const VERIFY_WITHIN: Duration = Duration::from_secs(45);
/// How often the room copy is read while waiting.
const VERIFY_EVERY: Duration = Duration::from_millis(500);
/// A stranger's add requests in one window, keyed by the device key that
/// signed them (the key made the invite too, so it cannot be borrowed).
const PER_REQUESTER: usize = 3;
const WINDOW: Duration = Duration::from_secs(10 * 60);
/// Strangers' adds joining or verifying at once. A cap on work in flight, not
/// a window: one stranger's burst ends as soon as its joins end, and never
/// locks out the others for minutes.
const STRANGER_JOINS: usize = 2;
/// A stranger's add requests in one window from one transport source: a
/// direct address prefix, or every relayed source together. Fresh keys
/// with self-made invites from one place cannot keep the join slots busy.
const PER_SOURCE: usize = 6;
/// How long a stranger's join may take; an owner's may take longer. Both
/// end well within the app's wait, so the task never outlives its answer.
const STRANGER_JOIN_WITHIN: Duration = Duration::from_secs(30);
const OWNER_JOIN_WITHIN: Duration = Duration::from_secs(55);
/// A join cut off by its timeout may still land later (the acceptance it
/// sent is admitted by the room). Its room stays pending this long, and the
/// bot leaves it the moment its copy shows the membership.
const CUT_OFF_WATCH: Duration = Duration::from_secs(60 * 60);
/// How often a cut-off room's membership is read.
const CUT_OFF_POLL: Duration = Duration::from_secs(5);
/// The most requesters one window remembers before it forgets empty ones.
const TRACKED_REQUESTERS: usize = 1_024;
/// The most request ids the replay cache holds; the freshness window bounds
/// it long before this.
const REPLAY_IDS: usize = 4_096;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn hex(bytes: &[u8; 32]) -> String {
    data_encoding::HEXLOWER.encode(bytes)
}

/// Whether a requester may add the bot under `policy`.
const fn policy_allows(policy: BotAddPolicy, owner: bool) -> bool {
    owner || matches!(policy, BotAddPolicy::Public)
}

fn response(request_id: [u8; 16], outcome: BotAddOutcome) -> BotAddResponse {
    BotAddResponse {
        version: WireVersion::new(),
        request_id,
        outcome,
        detail: BoundedString::new(outcome.as_str().to_owned())
            .unwrap_or_else(|_| unreachable!("an outcome name fits the detail")),
        ext: OpaqueExtensions::default(),
    }
}

/// The per-key window for strangers.
#[derive(Default)]
struct Limits {
    per: HashMap<Ed25519PublicKey, VecDeque<Instant>>,
}

impl Limits {
    fn admit(&mut self, requester: Ed25519PublicKey, now: Instant) -> bool {
        let live = |at: &Instant| now.saturating_duration_since(*at) < WINDOW;
        if self.per.len() >= TRACKED_REQUESTERS {
            self.per.retain(|_, window| {
                window.retain(live);
                !window.is_empty()
            });
        }
        let entry = self.per.entry(requester).or_default();
        entry.retain(live);
        if entry.len() >= PER_REQUESTER {
            return false;
        }
        entry.push_back(now);
        true
    }
}

/// One transport source of a request: a direct address prefix (an IPv4 /24,
/// an IPv6 /48), or every relayed source together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TransportSource {
    V4([u8; 3]),
    V6([u8; 6]),
    Relayed,
}

impl TransportSource {
    fn of(source: Option<std::net::IpAddr>) -> Self {
        match source {
            Some(std::net::IpAddr::V4(ip)) => {
                let [a, b, c, _] = ip.octets();
                Self::V4([a, b, c])
            }
            Some(std::net::IpAddr::V6(ip)) => {
                let octets = ip.octets();
                Self::V6([
                    octets[0], octets[1], octets[2], octets[3], octets[4], octets[5],
                ])
            }
            None => Self::Relayed,
        }
    }
}

/// The per-source window for strangers.
#[derive(Default)]
struct SourceLimits {
    per: HashMap<TransportSource, VecDeque<Instant>>,
}

impl SourceLimits {
    fn admit(&mut self, source: TransportSource, now: Instant) -> bool {
        let live = |at: &Instant| now.saturating_duration_since(*at) < WINDOW;
        if self.per.len() >= TRACKED_REQUESTERS {
            self.per.retain(|_, window| {
                window.retain(live);
                !window.is_empty()
            });
        }
        let entry = self.per.entry(source).or_default();
        entry.retain(live);
        if entry.len() >= PER_SOURCE {
            return false;
        }
        entry.push_back(now);
        true
    }
}

/// The request ids taken in the freshness window, so a replay is refused.
#[derive(Default)]
struct ReplayCache {
    seen: VecDeque<([u8; 16], Instant)>,
}

impl ReplayCache {
    fn take(&mut self, request_id: [u8; 16], now: Instant) -> bool {
        let window = Duration::from_millis(2 * hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        self.seen
            .retain(|(_, at)| now.saturating_duration_since(*at) < window);
        if self.seen.iter().any(|(id, _)| *id == request_id) {
            return false;
        }
        if self.seen.len() >= REPLAY_IDS {
            self.seen.pop_front();
        }
        self.seen.push_back((request_id, now));
        true
    }
}

/// One bot's add service.
pub struct AddService {
    account: Arc<dyn BotAccount>,
    bot: Arc<Bot>,
    limits: Mutex<Limits>,
    sources: Mutex<SourceLimits>,
    replay: Mutex<ReplayCache>,
    /// Rooms an add is joining or verifying now: a second add for the same
    /// room waits for none of it and answers `unavailable`.
    in_flight: Mutex<HashSet<RoomId>>,
    /// Strangers' adds joining or verifying now.
    stranger_joins: Mutex<usize>,
    verify_within: Duration,
    stranger_join_within: Duration,
    owner_join_within: Duration,
    cut_off_watch: Duration,
    cut_off_poll: Duration,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

/// Takes a room for one add and gives it back when dropped.
struct RoomClaim<'a> {
    rooms: &'a Mutex<HashSet<RoomId>>,
    room: RoomId,
}

impl Drop for RoomClaim<'_> {
    fn drop(&mut self) {
        lock(self.rooms).remove(&self.room);
    }
}

/// Holds one of the strangers' join slots and gives it back when dropped.
struct JoinSlot<'a>(&'a Mutex<usize>);

impl<'a> JoinSlot<'a> {
    fn take(slots: &'a Mutex<usize>) -> Option<Self> {
        let mut taken = lock(slots);
        (*taken < STRANGER_JOINS).then(|| {
            *taken += 1;
            Self(slots)
        })
    }
}

impl Drop for JoinSlot<'_> {
    fn drop(&mut self) {
        let mut taken = lock(self.0);
        *taken = taken.saturating_sub(1);
    }
}

/// Keeps a room the add just joined pending in the host (no events to the
/// script, no messages from it) until the requester is verified; dropped, it
/// releases the room.
struct PendingRoom<'a> {
    bot: &'a Bot,
    room: String,
    /// Handed to a cut-off watch, which releases the room itself.
    handed_over: bool,
}

impl Drop for PendingRoom<'_> {
    fn drop(&mut self) {
        if !self.handed_over {
            self.bot.host().release_room(&self.room);
        }
    }
}

impl AddService {
    pub fn start(account: Arc<dyn BotAccount>, bot: Arc<Bot>) -> Arc<Self> {
        let service = Self::new(account, bot);
        let runner = Arc::clone(&service);
        *lock(&service.task) = Some(tokio::spawn(async move { runner.run().await }));
        service
    }

    fn new(account: Arc<dyn BotAccount>, bot: Arc<Bot>) -> Arc<Self> {
        Arc::new(Self {
            account,
            bot,
            limits: Mutex::new(Limits::default()),
            sources: Mutex::new(SourceLimits::default()),
            replay: Mutex::new(ReplayCache::default()),
            in_flight: Mutex::new(HashSet::new()),
            stranger_joins: Mutex::new(0),
            verify_within: VERIFY_WITHIN,
            stranger_join_within: STRANGER_JOIN_WITHIN,
            owner_join_within: OWNER_JOIN_WITHIN,
            cut_off_watch: CUT_OFF_WATCH,
            cut_off_poll: CUT_OFF_POLL,
            task: Mutex::new(None),
        })
    }

    pub fn stop(&self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
        self.bot.host().end_all_cut_off_watches();
    }

    /// Watches again every room a cut-off join left unresolved (kept across
    /// restarts): each stays pending, and is left once the bot is a member.
    pub fn resume_cut_offs(&self) {
        for room in self.bot.host().cut_offs().rooms() {
            self.watch_cut_off(room);
        }
    }

    /// Answers every call on its own task, so one slow join never holds a
    /// preview or another room's add; the tasks end with this loop.
    async fn run(self: Arc<Self>) {
        self.resume_cut_offs();
        let mut calls = self.account.subscribe_bot_add_calls();
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                call = calls.recv() => {
                    let Some(call) = call else { break };
                    let service = Arc::clone(&self);
                    tasks.spawn(async move {
                        match call {
                            BotAddCall::Preview { request, reply } => {
                                let _ = reply.send(service.preview(request).await);
                            }
                            BotAddCall::Add {
                                request,
                                source,
                                reply,
                            } => {
                                let _ = reply.send(service.add(*request, source).await);
                            }
                        }
                    });
                }
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
    }

    fn own(&self) -> Option<AccountId> {
        self.account
            .account_id()
            .and_then(|account| data_encoding::HEXLOWER.decode(account.as_bytes()).ok())
            .and_then(|bytes| bytes.try_into().ok())
            .map(AccountId::from_bytes)
    }

    async fn preview(&self, request: BotAddPreviewRequest) -> Option<BotAddPreviewResponse> {
        if self.own() != Some(request.bot) || request.bot == request.requester {
            return None;
        }
        // Only someone holding a live code of this bot reads its card. The
        // card says nothing about the requester: whether it is an owner is
        // proved by the add, never answered to a mere claim.
        let live = self
            .ask(
                AccountCall::BotAddCodeLives {
                    code: request.code.as_str().to_owned(),
                },
                "live",
            )
            .await;
        if !live {
            return None;
        }
        let card = self.account.call(AccountCall::BotCard).await.ok()?;
        let settings = self.bot.settings();
        let name = BoundedString::new(card["name"].as_str().unwrap_or("Bot").to_owned()).ok()?;
        let about = card["about"]
            .as_str()
            .and_then(|about| BoundedString::new(about.to_owned()).ok());
        let avatar = card["avatarPng"]
            .as_str()
            .and_then(|png| data_encoding::BASE64.decode(png.as_bytes()).ok())
            .and_then(|bytes| BoundedBytes::new(bytes).ok());
        let commands: Vec<BotAddCardCommand> = card["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|command| {
                Some(BotAddCardCommand {
                    name: BoundedString::new(command["name"].as_str()?.to_owned()).ok()?,
                    description: BoundedString::new(command["description"].as_str()?.to_owned())
                        .ok()?,
                })
            })
            .take(BOT_ADD_CARD_COMMANDS)
            .collect();
        Some(BotAddPreviewResponse {
            version: WireVersion::new(),
            request_id: request.request_id,
            bot: request.bot,
            name,
            about,
            automated: card["automated"].as_bool().unwrap_or(true),
            avatar,
            commands: BoundedVec::new(commands).ok()?,
            policy: settings.add_policy,
            ext: OpaqueExtensions::default(),
        })
    }

    async fn ask(&self, call: AccountCall, field: &str) -> bool {
        self.account
            .call(call)
            .await
            .ok()
            .and_then(|value| value[field].as_bool())
            .unwrap_or(false)
    }

    async fn add(
        &self,
        request: BotAddRequest,
        source: Option<std::net::IpAddr>,
    ) -> BotAddResponse {
        let request_id = request.unsigned.request_id;
        let outcome = match self.decide(&request, TransportSource::of(source)).await {
            Ok(outcome) | Err(outcome) => outcome,
        };
        tracing::info!(
            bot = %self.bot.name(),
            requester = %hex(request.unsigned.requester.as_bytes()),
            room = %hex(request.unsigned.room_id.as_bytes()),
            outcome = outcome.as_str(),
            "bot add request"
        );
        // The operator's log keeps every answer (the app only ever sees the
        // closed outcome); a precheck refusal also says why.
        self.bot.host().logs().append(&format!(
            "[add] request from {} for room {}: {}",
            hex(request.unsigned.requester.as_bytes()),
            hex(request.unsigned.room_id.as_bytes()),
            outcome.as_str()
        ));
        response(request_id, outcome)
    }

    async fn decide(
        &self,
        request: &BotAddRequest,
        source: TransportSource,
    ) -> Result<BotAddOutcome, BotAddOutcome> {
        let unsigned = &request.unsigned;
        if self.own() != Some(unsigned.bot) {
            return Err(BotAddOutcome::Unavailable);
        }
        if unsigned.issued_at_ms.abs_diff(now_ms()) > hub_core::limits::ALLOWED_CLOCK_SKEW_MS {
            return Err(BotAddOutcome::Expired);
        }
        let check_invite = |link: &str| {
            hub_app::precheck_bot_add_request_explained(request, link).map_err(|(outcome, why)| {
                self.bot
                    .host()
                    .logs()
                    .append(&format!("[add] refused before any join: {why}"));
                outcome
            })
        };
        let input = unsigned.invite.as_str();
        let by_code = hub_app::ScopedJoinPreviewer::is_space_code(input);
        if by_code {
            // Authenticate before any lookup. The lookup itself also waits for
            // replay, owner policy, rate and concurrency checks below.
            hub_crypto::verify_bot_add_request_signature(unsigned.requester_public_key, request)
                .map_err(|_| BotAddOutcome::Unverified)?;
        } else {
            check_invite(input)?;
        }
        if !lock(&self.replay).take(unsigned.request_id, Instant::now()) {
            return Err(BotAddOutcome::Expired);
        }
        let live = self
            .ask(
                AccountCall::BotAddCodeLives {
                    code: unsigned.code.as_str().to_owned(),
                },
                "live",
            )
            .await;
        if !live {
            return Err(BotAddOutcome::UnknownCode);
        }
        let requester = hex(unsigned.requester.as_bytes());
        let claims_owner = self.bot.is_owner(&requester);
        let owner = claims_owner
            && self
                .ask(
                    AccountCall::BotAddRequesterKnown {
                        request: request.clone(),
                    },
                    "known",
                )
                .await;
        if claims_owner && !owner {
            // An owner's account named by a device this account does not know
            // as that owner's: never the owner's request.
            return Err(BotAddOutcome::Unverified);
        }
        if !policy_allows(self.bot.settings().add_policy, owner) {
            return Err(BotAddOutcome::OwnersOnly);
        }
        if unsigned.mode == BotAddMode::Mirror && !owner {
            return Err(BotAddOutcome::MirrorNotAllowed);
        }
        if !owner
            && (!lock(&self.sources).admit(source, Instant::now())
                || !lock(&self.limits).admit(unsigned.requester_public_key, Instant::now()))
        {
            return Err(BotAddOutcome::RateLimited);
        }
        let _slot = if owner {
            None
        } else {
            Some(JoinSlot::take(&self.stranger_joins).ok_or(BotAddOutcome::RateLimited)?)
        };
        let _claim = {
            let mut rooms = lock(&self.in_flight);
            if !rooms.insert(unsigned.room_id) {
                return Err(BotAddOutcome::Unavailable);
            }
            RoomClaim {
                rooms: &self.in_flight,
                room: unsigned.room_id,
            }
        };
        // Code lookup and redemption share the existing join budget.
        let within = if owner {
            self.owner_join_within
        } else {
            self.stranger_join_within
        };
        let deadline = Instant::now() + within;
        let resolved;
        let invite = if by_code {
            resolved = tokio::time::timeout(
                within,
                self.account.call(AccountCall::ResolveJoin {
                    input: input.to_owned(),
                }),
            )
            .await
            .map_err(|_| BotAddOutcome::JoinFailed)?
            .map_err(|_| BotAddOutcome::JoinFailed)?;
            let link = resolved.as_str().ok_or(BotAddOutcome::Invalid)?;
            check_invite(link)?;
            link
        } else {
            input
        };
        let room = hex(unsigned.room_id.as_bytes());
        // A cut-off join of this room may still be landing: this add takes its
        // room over, so the old watch can never leave a room this add verified,
        // and a membership it finds counts as the cut-off join's, not its own.
        let inherited = {
            let _scope = self.bot.host().cut_offs().scope(&room);
            let room_lock = self.bot.host().cut_offs().room_lock(&room);
            let _guard = room_lock.lock().await;
            self.bot.host().cut_offs().claim(&room).0
        };
        let was_member = self
            .ask(
                AccountCall::IsMember {
                    space: room.clone(),
                },
                "member",
            )
            .await;
        // A room this call joins, or inherits from a cut-off join, stays
        // pending until the requester is verified: the script sees none of it
        // and sends nothing into it, and a mirror starts only after.
        let mut pending = (!was_member || inherited).then(|| {
            self.bot.host().hold_room(&room);
            PendingRoom {
                bot: &self.bot,
                room: room.clone(),
                handed_over: false,
            }
        });
        let decided = self
            .join_and_verify(request, invite, &room, deadline, was_member, inherited)
            .await;
        match decided {
            Ok(outcome) => Ok(outcome),
            Err((outcome, watch)) => {
                if watch {
                    // The cut-off join (this one, or the one inherited) may
                    // still land: the room stays pending under a new watch.
                    if let Some(pending) = pending.as_mut() {
                        pending.handed_over = true;
                    }
                    self.watch_cut_off(room);
                }
                Err(outcome)
            }
        }
    }

    /// Joins `room` unless the bot is in it, verifies the requester on its own
    /// copy and starts a proven owner's mirror. A refusal says whether a
    /// cut-off join may still land (`true`): the caller then watches the room.
    async fn join_and_verify(
        &self,
        request: &BotAddRequest,
        invite: &str,
        room: &str,
        deadline: Instant,
        was_member: bool,
        inherited: bool,
    ) -> Result<BotAddOutcome, (BotAddOutcome, bool)> {
        let unsigned = &request.unsigned;
        if !was_member {
            let joined = tokio::time::timeout(
                deadline.saturating_duration_since(Instant::now()),
                self.bot.execute(
                    ControlCommand::JoinSpace {
                        invite: invite.to_owned(),
                        mode: Some(SpaceMode::Standard),
                    },
                    &Origin::Local,
                ),
            )
            .await;
            match joined {
                Ok(Ok(value)) if value["space"].as_str() == Some(room) => {}
                Ok(Ok(_)) => {
                    self.leave(room).await;
                    return Err((BotAddOutcome::JoinFailed, inherited));
                }
                Ok(Err(ControlError { code, .. })) => {
                    tracing::info!(bot = %self.bot.name(), %code, "bot add: the join failed");
                    return Err((BotAddOutcome::JoinFailed, inherited));
                }
                Err(_) => {
                    // A join cut off half way may have landed, or may land later
                    // (its acceptance is out): leave now, and watch the room.
                    tracing::info!(bot = %self.bot.name(), "bot add: the join timed out");
                    self.leave(room).await;
                    return Err((BotAddOutcome::JoinFailed, true));
                }
            }
        }
        if let Err(refusal) = self.verify(room, request, invite).await {
            // A membership this add made, or one inherited from a cut-off
            // join, is never kept for a requester the room refused.
            if !was_member || inherited {
                self.leave(room).await;
            }
            return Err((refusal, inherited));
        }
        if unsigned.mode == BotAddMode::Mirror {
            // Only a proven owner reaches here asking for mirror.
            if let Err(ControlError { code, .. }) = self
                .bot
                .execute(
                    ControlCommand::MirrorSet {
                        space: room.to_owned(),
                        on: true,
                        files: None,
                        limit: None,
                    },
                    &Origin::Owner(hex(unsigned.requester.as_bytes())),
                )
                .await
            {
                tracing::info!(bot = %self.bot.name(), %code, "bot add: mirror did not start");
            }
        }
        Ok(if was_member && !inherited {
            BotAddOutcome::AlreadyMember
        } else {
            BotAddOutcome::Joined
        })
    }

    /// Keeps a cut-off join's room pending (no script events, no messages,
    /// no mirror), noted on disk, and leaves it as soon as this account's copy
    /// shows it a member, or at [`CUT_OFF_WATCH`]'s end if it is one then;
    /// then releases it. A claim of the room (`crate::cut_off`) ends the
    /// watch; the room's lock keeps a leave from landing after one.
    fn watch_cut_off(&self, room: String) {
        let account = Arc::clone(&self.account);
        let bot = Arc::clone(&self.bot);
        let (watch, poll) = (self.cut_off_watch, self.cut_off_poll);
        bot.host().hold_room(&room);
        let id = bot.host().cut_offs().begin(&room);
        let key = room.clone();
        let task = tokio::spawn(async move {
            let deadline = Instant::now() + watch;
            loop {
                tokio::time::sleep(poll.min(deadline.saturating_duration_since(Instant::now())))
                    .await;
                let at_deadline = Instant::now() >= deadline;
                let member = account
                    .call(AccountCall::IsMember {
                        space: room.clone(),
                    })
                    .await
                    .ok()
                    .and_then(|value| value["member"].as_bool())
                    .unwrap_or(false);
                if !member && !at_deadline {
                    continue;
                }
                let cut_offs = bot.host().cut_offs();
                let _scope = cut_offs.scope(&room);
                let room_lock = cut_offs.room_lock(&room);
                let _guard = room_lock.lock().await;
                if !cut_offs.is_current(&room, id) {
                    // Claimed meanwhile: the room is someone else's now.
                    return;
                }
                if member {
                    tracing::info!(bot = %bot.name(), "bot add: a cut-off join landed; leaving");
                    let _ = bot
                        .execute(
                            ControlCommand::LeaveSpace {
                                space: room.clone(),
                            },
                            &Origin::Local,
                        )
                        .await;
                }
                if cut_offs.resolve(&room, id) {
                    bot.host().release_room(&room);
                }
                return;
            }
        });
        self.bot
            .host()
            .cut_offs()
            .watching(&key, id, task.abort_handle());
    }

    async fn leave(&self, room: &str) {
        let _ = self
            .bot
            .execute(
                ControlCommand::LeaveSpace {
                    space: room.to_owned(),
                },
                &Origin::Local,
            )
            .await;
    }

    /// Reads the bot's own copy of the room until it proves the requester's
    /// right, or the deadline passes; the last refusal it read is the answer.
    async fn verify(
        &self,
        room: &str,
        request: &BotAddRequest,
        invite: &str,
    ) -> Result<(), BotAddOutcome> {
        let deadline = Instant::now() + self.verify_within;
        loop {
            let answer = self
                .account
                .call(AccountCall::VerifyBotAddRequest {
                    space: room.to_owned(),
                    invite: invite.to_owned(),
                    request: request.clone(),
                })
                .await
                .ok();
            let refusal = match answer {
                Some(value) if value["verified"].as_bool() == Some(true) => return Ok(()),
                Some(value) => value["refusal"]
                    .as_str()
                    .and_then(BotAddOutcome::parse)
                    .filter(|outcome| !outcome.is_success())
                    .unwrap_or(BotAddOutcome::NotAllowed),
                None => BotAddOutcome::NotAllowed,
            };
            if Instant::now() >= deadline {
                return Err(refusal);
            }
            tokio::time::sleep(VERIFY_EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests;
