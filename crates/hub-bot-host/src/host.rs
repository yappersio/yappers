//! One bot's host: its account, its script (when one is set), its key-value store and its log.
//! It routes the account's events to the script and executes what the script asks as that
//! account. A bot is a normal member: every action is checked by the Space's roles, pacing,
//! timeouts and AutoMod, and a refusal comes back as its protocol error.
use crate::account::{AccountCall, AccountError, BotAccount, BoxFuture, YappSource};
use crate::ai_consent::{self, AiConsent, ConsentState, Consents, Decider, Press, SpaceConsent};
use crate::events::{EventSource, Routed};
use crate::kv::{KvError, KvStore};
use crate::lifecycle::{SpaceChange, SpaceTracker, read_spaces};
use crate::logs::LogRing;
use crate::package;
use crate::protocol::{self, ErrorCode, Refusal, SlashCommand};
use crate::schedule::{JobSpec, ScheduleError, Scheduler};
use crate::supervisor::{self, Handle, Host, Limits, Spec};
use hub_app::{
    BotHostDeclarations, BotHostStatus, BotInteractionEvent, BotInteractionEventKind,
    BotMethodCounts, BotReplyAnswer, HostValueKind, ScopedBotRich, StateInvalidation,
    StateInvalidationScope, YappMethodRule, YappParamSpec,
};
use hub_core::{
    bot_host_value::HostValue,
    bot_interaction::{BotCallId, BotReplyError, YAPP_RESULT_BYTES, valid_yapp_method},
    ids::{AccountId, RoomId},
    webxdc::{WEBXDC_INSTANCE_ID_BYTES, WEBXDC_MAX_SUMMARY_BYTES, WEBXDC_MAX_UPDATE_BYTES},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// The app's timeout lengths; a request is rounded up to the next one (at most a week).
const TIMEOUTS_MS: [u64; 6] = [
    60_000,
    5 * 60_000,
    10 * 60_000,
    60 * 60_000,
    24 * 60 * 60_000,
    7 * 24 * 60 * 60_000,
];
/// Command invocations remembered for ephemeral replies.
const INVOCATIONS: usize = 1_000;
/// How long a typed `admin` command reuses a member's owner-or-Admin standing.
const STANDING_TTL: Duration = Duration::from_secs(5);
const MAX_MEMBERS_PAGE: u64 = 500;
const MAX_FILES: usize = 10;
/// The largest `.xdc` a bot may send (the host's reader cap).
pub const MAX_YAPP_BYTES: u64 = 10 * 1024 * 1024;
/// Updates read per `yapp_update` pass.
const MAX_YAPP_UPDATES: usize = 50;
/// The longest poll a bot may schedule.
const MAX_POLL_SECONDS: u64 = 365 * 24 * 60 * 60;
/// Request latencies kept for the percentiles `status` reports.
const LATENCIES: usize = 4_096;
/// How often the lifecycle task looks at due ticks, `ready` and the Space list.
const LIFECYCLE_BEAT: Duration = Duration::from_secs(1);
/// The Space list is read at least every this many beats (and on a change that touches it).
const SPACE_CHECK_BEATS: u64 = 15;
/// Changed schedules are sealed at most every this many beats (and on stop), off the lock.
const SCHEDULE_WRITE_BEATS: u64 = 5;
/// `ready` waits this long for the network after a script's hello, then comes anyway.
const READY_WAIT: Duration = Duration::from_secs(30);
/// `/ai-status` is answered at most once per Space in this window, so a member cannot make the
/// bot flood a channel.
const AI_STATUS_EVERY: Duration = Duration::from_secs(60);
/// The command list is published at most once in this window (the last list wins): every
/// publish is a signed profile revision announced to every friend and Space, so a script that
/// registers in a loop must not turn into a flood.
const PUBLISH_EVERY: Duration = Duration::from_secs(3);
/// Verified interactions waiting for the host, in order; past this a call is answered
/// `host_unavailable` at once.
const INTERACTION_QUEUE: usize = 256;

/// The events and channels a script wants; `None` means everything the bot can read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Subscription {
    channels: Option<BTreeSet<String>>,
    events: Option<BTreeSet<String>>,
}

impl Subscription {
    fn allows(&self, event_name: &str, event: &Value) -> bool {
        // An interaction is addressed to this bot and reaches the handler that registered it,
        // whatever channel filter the script set.
        if event_name == "interaction" {
            return true;
        }
        if let Some(events) = &self.events
            && !events.contains(event_name)
        {
            return false;
        }
        if let Some(channels) = &self.channels {
            let Some(channel) = event["channel"].as_str() else {
                return false;
            };
            if !channels.contains(channel) {
                return false;
            }
        }
        true
    }
}

struct Running {
    handle: Handle,
    dir: PathBuf,
    tmp: Option<PathBuf>,
}

/// One bot account and its script.
pub struct BotHost {
    name: String,
    account: Arc<dyn BotAccount>,
    kv: KvStore,
    logs: LogRing,
    running: Mutex<Option<Running>>,
    commands: Mutex<Vec<SlashCommand>>,
    invocations: Mutex<VecDeque<(String, String)>>,
    /// Recent owner-or-Admin standings `(space, account)` for typed `admin` commands, so a
    /// burst of them asks the member list once (`STANDING_TTL`).
    standings: Mutex<BTreeMap<(String, String), (Instant, bool)>>,
    latencies: Mutex<VecDeque<Duration>>,
    subscription: Mutex<Subscription>,
    /// What the script registered (custom-id prefixes and Yapp methods), mirrored into the app.
    declarations: Mutex<BotHostDeclarations>,
    /// A script started: its manifest's `listen` must replace the filter.
    listen_dirty: AtomicBool,
    limits: Limits,
    /// Stopped scripts that could not be killed (`status` shows it).
    stop_failures: std::sync::atomic::AtomicU64,
    /// Rooms an "Add a bot" request just joined, until the requester is
    /// verified: the script gets no event from them and sends nothing into
    /// them (`crate::add`).
    pending_rooms: Mutex<BTreeSet<String>>,
    /// The rooms an add's join was cut off for (`crate::cut_off`): whoever
    /// takes a room over (a later add, an owner's or the operator's
    /// `join_space`) claims it.
    cut_offs: crate::cut_off::CutOffRooms,
    /// The script's scheduled jobs (`crate::schedule`).
    schedules: Mutex<Scheduler>,
    /// Wakes the lifecycle task when a job changed or a tick was answered.
    schedule_wake: tokio::sync::Notify,
    /// The monotonic origin of open ticks' timeouts.
    clock: Instant,
    /// A script run said hello and has not ended: ticks and lifecycle events reach it.
    live: AtomicBool,
    /// The Space list the last lifecycle look saw (`crate::lifecycle`).
    spaces: tokio::sync::Mutex<SpaceTracker>,
    /// Set the list read again at the next beat.
    spaces_dirty: AtomicBool,
    /// Bound (Spaces this bot is leaving, freed when the list no longer shows them): their
    /// `space_left` says `left`.
    leaving: Mutex<BTreeSet<String>>,
    /// When the running script's hello went out, while its `ready` is still owed.
    ready_since: Mutex<Option<Instant>>,
    /// The event follower read its first look at every Space: events are live.
    primed: AtomicBool,
    /// Each Space's AI consent (docs/design/bot-mcp.md 5.8), the host's own, never the script's.
    consents: Consents,
    /// When `/ai-status` last answered in each Space.
    ai_status_answered: Mutex<BTreeMap<String, Instant>>,
    /// Every routed event of another account, for the bot's MCP server (its own watch ring),
    /// whether a script runs or not; nothing is sent while nobody listens.
    #[cfg(feature = "mcp")]
    mcp_events: tokio::sync::broadcast::Sender<Routed>,
    /// One consent change at a time (presses, the operator's ask and off, `/ai-off`).
    consent_gate: tokio::sync::Mutex<()>,
    /// When the command list was last published, and whether a later change waits.
    publish: Mutex<(Option<Instant>, bool)>,
}

/// What a lookup of a consent card saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardSeen {
    Shown,
    /// Positively seen deleted (a moderator removed it).
    Deleted,
    /// Not seen either way (lookup failed, out of the stored window).
    Unknown,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(error: AccountError) -> Refusal {
    Refusal::new(ErrorCode::from_app(&error.code), error.code)
}

fn text<'a>(body: &'a Value, field: &str) -> Result<&'a str, Refusal> {
    body[field]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Refusal::invalid(format!("{field} is required")))
}

fn optional(body: &Value, field: &str) -> Option<String> {
    body[field]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The app's timeout length for a request of `seconds`.
pub fn timeout_ms(seconds: u64) -> u64 {
    let wanted = seconds.saturating_mul(1000);
    TIMEOUTS_MS
        .iter()
        .copied()
        .find(|ms| *ms >= wanted)
        .unwrap_or(TIMEOUTS_MS[TIMEOUTS_MS.len() - 1])
}

/// A file a bot sends: a relative path inside its own folder that exists.
pub fn bot_file(dir: &Path, path: &str) -> Result<PathBuf, Refusal> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(Refusal::new(
            ErrorCode::Forbidden,
            format!("{path} is not a relative path in the bot's folder"),
        ));
    }
    let joined = dir.join(relative);
    let resolved = joined
        .canonicalize()
        .map_err(|_| Refusal::new(ErrorCode::NotFound, format!("no file {path}")))?;
    let base = dir
        .canonicalize()
        .map_err(|_| Refusal::new(ErrorCode::Internal, "the bot folder is gone"))?;
    if !resolved.starts_with(&base) || !resolved.is_file() {
        return Err(Refusal::new(
            ErrorCode::Forbidden,
            format!("{path} is not a file in the bot's folder"),
        ));
    }
    Ok(resolved)
}

/// `yapp` as the protocol names it: a catalog id, or `package:<path>` for a `.xdc`
/// inside the bot's own folder, bounded by the reader's bundle cap.
pub fn yapp_source(dir: &Path, yapp: &str) -> Result<YappSource, Refusal> {
    let Some(path) = yapp.strip_prefix("package:") else {
        if yapp.is_empty() || yapp.len() > 200 || yapp.chars().any(char::is_control) {
            return Err(Refusal::invalid(
                "yapp is a catalog id or package:<path to a .xdc>",
            ));
        }
        return Ok(YappSource::Catalog {
            id: yapp.to_owned(),
        });
    };
    let resolved = bot_file(dir, path)?;
    if !resolved
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xdc"))
    {
        return Err(Refusal::invalid("a Yapp is a .xdc file"));
    }
    let size = std::fs::metadata(&resolved)
        .map_err(|_| Refusal::new(ErrorCode::NotFound, format!("no file {path}")))?
        .len();
    if size == 0 || size > MAX_YAPP_BYTES {
        return Err(Refusal::invalid(format!(
            "a Yapp is 1 to {MAX_YAPP_BYTES} bytes"
        )));
    }
    Ok(YappSource::Package { path: resolved })
}

/// The summary line of an update payload: its `summary` string, clipped to the
/// update bound with control characters made spaces.
fn update_summary(payload: &Value) -> String {
    let Some(summary) = payload["summary"].as_str() else {
        return String::new();
    };
    let mut out = String::new();
    for character in summary.chars() {
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if out.len() + character.len_utf8() > WEBXDC_MAX_SUMMARY_BYTES {
            break;
        }
        out.push(character);
    }
    out
}

/// Whether `value` is a 64-character hex id.
fn hex_id(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The rest before a Yapp read that could not finish goes on (the script's queue is full, or the
/// account did not answer); it doubles up to the longest while nothing is delivered.
const YAPP_RETRY: Duration = Duration::from_millis(250);
const YAPP_RETRY_MAX: Duration = Duration::from_secs(5);

/// A5: folds every queued notice into one pending read per instance. True when notices were
/// missed: any instance may have moved.
fn drain_yapp_notices(
    notices: &mut tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice>,
    dirty: &mut BTreeSet<String>,
) -> bool {
    use tokio::sync::broadcast::error::TryRecvError;
    let mut missed = false;
    loop {
        match notices.try_recv() {
            Ok(notice) => {
                dirty.insert(data_encoding::HEXLOWER.encode(&notice.instance));
            }
            Err(TryRecvError::Lagged(_)) => missed = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => return missed,
        }
    }
}

/// The `p`-th percentile of `durations`, in milliseconds.
fn percentile(durations: &VecDeque<Duration>, p: f64) -> Option<u64> {
    if durations.is_empty() {
        return None;
    }
    let mut sorted: Vec<Duration> = durations.iter().copied().collect();
    sorted.sort_unstable();
    let index = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    Some(u64::try_from(sorted[index].as_millis()).unwrap_or(u64::MAX))
}

fn hex_bytes<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let bytes = data_encoding::HEXLOWER.decode(text.as_bytes()).ok()?;
    bytes.try_into().ok()
}

/// The host value kind an optional params schema names.
fn value_kind(name: &str) -> Option<HostValueKind> {
    Some(match name {
        "null" => HostValueKind::Null,
        "boolean" | "bool" => HostValueKind::Bool,
        "integer" | "int" => HostValueKind::Integer,
        "number" => HostValueKind::Number,
        "string" => HostValueKind::String,
        "list" | "array" => HostValueKind::List,
        "map" | "object" => HostValueKind::Map,
        "any" => HostValueKind::Any,
        _ => return None,
    })
}

/// A method's optional params schema: `{properties: {name: {type}}, required: [name],
/// additionalProperties: false}`.
fn param_spec(value: &Value) -> Result<YappParamSpec, Refusal> {
    if !protocol::safe_keys(value) {
        return Err(Refusal::invalid("params holds a forbidden key"));
    }
    let Some(object) = value.as_object() else {
        return Err(Refusal::invalid("params must be a schema object"));
    };
    let mut required = BTreeSet::new();
    if let Some(names) = object.get("required") {
        for name in names
            .as_array()
            .ok_or_else(|| Refusal::invalid("required must be an array of names"))?
        {
            required.insert(
                name.as_str()
                    .ok_or_else(|| Refusal::invalid("required must name fields"))?
                    .to_owned(),
            );
        }
    }
    let mut fields = BTreeMap::new();
    if let Some(properties) = object.get("properties") {
        let properties = properties
            .as_object()
            .ok_or_else(|| Refusal::invalid("properties must be an object"))?;
        for (name, field) in properties {
            let kind = field
                .get("type")
                .and_then(Value::as_str)
                .and_then(value_kind)
                .ok_or_else(|| Refusal::invalid(format!("field {name:?} has no known type")))?;
            fields.insert(name.clone(), (kind, required.contains(name)));
        }
    }
    if !required.iter().all(|name| fields.contains_key(name)) {
        return Err(Refusal::invalid("required names an undeclared field"));
    }
    let allow_other_keys = object
        .get("additionalProperties")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(YappParamSpec {
        fields,
        allow_other_keys,
    })
}

/// What a script's `declare_host` names, checked and turned into the app's declarations.
fn declarations(input: protocol::HostDeclaration) -> Result<BotHostDeclarations, Refusal> {
    if input.components.len() > protocol::MAX_COMPONENT_PREFIXES {
        return Err(Refusal::invalid(format!(
            "at most {} component prefixes",
            protocol::MAX_COMPONENT_PREFIXES
        )));
    }
    let mut prefixes = BTreeSet::new();
    for prefix in input.components {
        if prefix.is_empty()
            || prefix.len() > protocol::MAX_PREFIX_BYTES
            || prefix.chars().any(char::is_control)
        {
            return Err(Refusal::invalid(
                "a custom-id prefix is 1 to 64 plain bytes",
            ));
        }
        if prefix.starts_with(ai_consent::PREFIX) {
            return Err(Refusal::invalid(format!(
                "the custom-id prefix {} is the host's",
                ai_consent::PREFIX
            )));
        }
        if !prefixes.insert(prefix) {
            return Err(Refusal::invalid("a custom-id prefix is declared twice"));
        }
    }
    if input.yapp.len() > protocol::MAX_YAPP_METHODS {
        return Err(Refusal::invalid(format!(
            "at most {} Yapp methods",
            protocol::MAX_YAPP_METHODS
        )));
    }
    let mut methods: BTreeMap<[u8; WEBXDC_INSTANCE_ID_BYTES], BTreeMap<String, YappMethodRule>> =
        BTreeMap::new();
    for method in input.yapp {
        let instance = hex_bytes::<WEBXDC_INSTANCE_ID_BYTES>(&method.instance)
            .ok_or_else(|| Refusal::invalid("a Yapp instance is 32 hex characters"))?;
        if !valid_yapp_method(&method.method) {
            return Err(Refusal::invalid("a method is 1 to 32 of [a-z0-9_.-]"));
        }
        if method.roles.len() > protocol::MAX_METHOD_ROLES {
            return Err(Refusal::invalid("a method has at most 16 roles"));
        }
        let mut roles = Vec::with_capacity(method.roles.len());
        for role in &method.roles {
            roles.push(hub_core::ids::RoomOperationId::from_bytes(
                hex_bytes::<32>(role)
                    .ok_or_else(|| Refusal::invalid("a role is 64 hex characters"))?,
            ));
        }
        let params = method.params.as_ref().map(param_spec).transpose()?;
        let rule = YappMethodRule {
            roles,
            params,
            cooldown_ms: method.cooldown_ms,
        };
        if methods
            .entry(instance)
            .or_default()
            .insert(method.method, rule)
            .is_some()
        {
            return Err(Refusal::invalid(
                "a method is declared twice for its instance",
            ));
        }
    }
    Ok(BotHostDeclarations {
        custom_id_prefixes: prefixes.into_iter().collect(),
        yapp_methods: methods,
    })
}

/// The embed and buttons of `record`'s consent card.
/// The consent card's text (never empty: the app refuses a message with neither text nor an
/// attachment) and its embed and buttons.
fn card_rich(record: &SpaceConsent) -> Result<(String, ScopedBotRich), Refusal> {
    let card = ai_consent::card(record);
    Ok((
        card["text"].as_str().unwrap_or_default().to_owned(),
        ScopedBotRich {
            embeds: protocol::parse_embeds(&card, "embeds", 0)
                .map_err(|error| Refusal::new(ErrorCode::Internal, error))?,
            components: protocol::parse_components(&card, "components")
                .map_err(|error| Refusal::new(ErrorCode::Internal, error))?,
        },
    ))
}

/// Whether `kind` is part of `declarations` (the script's own surface, checked again here so a
/// stale event never reaches a handler that is gone).
fn declared(declarations: &BotHostDeclarations, kind: &BotInteractionEventKind) -> bool {
    match kind {
        BotInteractionEventKind::Component { custom_id, .. } => declarations
            .custom_id_prefixes
            .iter()
            .any(|prefix| custom_id.starts_with(prefix.as_str())),
        BotInteractionEventKind::YappCall {
            instance, method, ..
        } => declarations
            .yapp_methods
            .get(instance)
            .is_some_and(|methods| methods.contains_key(method)),
    }
}

/// One interaction in the protocol's shape.
fn interaction_event(event: &BotInteractionEvent) -> Value {
    let mut fields = json!({
        "channel": data_encoding::HEXLOWER.encode(event.channel_id.as_bytes()),
        "thread": Value::Null,
        "call_id": data_encoding::HEXLOWER.encode(&event.call_id),
        "sender": data_encoding::HEXLOWER.encode(event.sender.as_bytes()),
        "sender_device": data_encoding::HEXLOWER.encode(event.sender_device.as_bytes()),
        "roles": event.roles.iter().map(|role| data_encoding::HEXLOWER.encode(role.as_bytes())).collect::<Vec<_>>(),
        "message": match &event.kind {
            BotInteractionEventKind::Component { message, .. }
            | BotInteractionEventKind::YappCall { message, .. } => data_encoding::HEXLOWER.encode(message.as_bytes()),
        },
    });
    match &event.kind {
        BotInteractionEventKind::Component {
            custom_id, values, ..
        } => {
            fields["kind"] = json!("component");
            fields["custom_id"] = json!(custom_id);
            fields["values"] = json!(values);
        }
        BotInteractionEventKind::YappCall {
            instance,
            sender_addr,
            method,
            params,
            ..
        } => {
            fields["kind"] = json!("yapp_call");
            fields["instance"] = json!(data_encoding::HEXLOWER.encode(instance));
            fields["sender_addr"] = json!(sender_addr);
            fields["method"] = json!(method);
            fields["params"] = params.to_json_value();
        }
    }
    let mut value = protocol::event("interaction", fields);
    value["space"] = json!(data_encoding::HEXLOWER.encode(event.room_id.as_bytes()));
    value
}

/// The interaction answer one request body names.
fn reply_answer(body: &Value) -> Result<BotReplyAnswer, Refusal> {
    let named = ["ack", "ephemeral", "result", "error"]
        .iter()
        .filter(|field| body.get(**field).is_some_and(|value| !value.is_null()))
        .count();
    if named != 1 {
        return Err(Refusal::invalid(
            "one of ack, ephemeral, result or error is required",
        ));
    }
    if body["ack"] == true {
        return Ok(BotReplyAnswer::Ack);
    }
    if let Some(code) = body["error"].as_str() {
        let code = BotReplyError::ALL
            .into_iter()
            .find(|known| known.name() == code)
            .ok_or_else(|| Refusal::invalid("an error is one of the closed codes"))?;
        return Ok(BotReplyAnswer::Error(code));
    }
    if let Some(ephemeral) = body.get("ephemeral") {
        let (text, embeds) = match ephemeral {
            Value::String(text) => (Some(text.clone()), None),
            Value::Object(object) => {
                let text = object
                    .get("text")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let embeds = if object.contains_key("embeds") {
                    Some(
                        protocol::parse_embeds(ephemeral, "embeds", 0)
                            .map_err(Refusal::invalid)?
                            .unwrap_or_default(),
                    )
                } else {
                    None
                };
                (text, embeds)
            }
            _ => return Err(Refusal::invalid("ephemeral is text or {text, embeds}")),
        };
        return Ok(BotReplyAnswer::Ephemeral {
            text,
            embeds: embeds.unwrap_or_default(),
        });
    }
    let result = body
        .get("result")
        .ok_or_else(|| Refusal::invalid("result is required"))?;
    let value = HostValue::from_json_value(result)
        .map_err(|error| Refusal::invalid(format!("result: {error}")))?;
    value
        .encode(YAPP_RESULT_BYTES)
        .map_err(|error| Refusal::invalid(format!("result: {error}")))?;
    Ok(BotReplyAnswer::YappResult(value))
}

/// The host status in `status`'s JSON shape.
fn host_status_json(status: &BotHostStatus) -> Value {
    let methods: serde_json::Map<String, Value> = status
        .methods
        .iter()
        .map(|(method, counts): (&String, &BotMethodCounts)| {
            (
                method.clone(),
                json!({
                    "calls": counts.calls,
                    "refused": counts.refused,
                    "rate_limited": counts.rate_limited,
                }),
            )
        })
        .collect();
    json!({
        "received": status.received,
        "delivered": status.delivered,
        "replied": status.replied,
        "timed_out": status.timed_out,
        "refused": status.refused,
        "methods": methods,
    })
}

impl BotHost {
    /// The limits its script runs under (the run-as user among them).
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The host of `account`'s bot; its kv store and log live sealed in the account's folder.
    pub fn new(name: &str, account: Arc<dyn BotAccount>, limits: Limits) -> Arc<Self> {
        let dir = account.data_dir();
        let kv = KvStore::open(&dir);
        kv.set_limit(limits.kv_limit);
        Arc::new(Self {
            name: name.to_owned(),
            kv,
            logs: LogRing::open(&dir),
            account,
            running: Mutex::new(None),
            commands: Mutex::new(Vec::new()),
            invocations: Mutex::new(VecDeque::new()),
            standings: Mutex::new(BTreeMap::new()),
            latencies: Mutex::new(VecDeque::new()),
            subscription: Mutex::new(Subscription::default()),
            declarations: Mutex::new(BotHostDeclarations::default()),
            listen_dirty: AtomicBool::new(false),
            limits,
            stop_failures: std::sync::atomic::AtomicU64::new(0),
            pending_rooms: Mutex::new(BTreeSet::new()),
            cut_offs: crate::cut_off::CutOffRooms::open(&dir),
            schedules: Mutex::new(Scheduler::open(&dir)),
            schedule_wake: tokio::sync::Notify::new(),
            clock: Instant::now(),
            live: AtomicBool::new(false),
            spaces: tokio::sync::Mutex::new(SpaceTracker::default()),
            spaces_dirty: AtomicBool::new(false),
            leaving: Mutex::new(BTreeSet::new()),
            ready_since: Mutex::new(None),
            primed: AtomicBool::new(false),
            consents: Consents::open(&dir),
            ai_status_answered: Mutex::new(BTreeMap::new()),
            #[cfg(feature = "mcp")]
            mcp_events: tokio::sync::broadcast::channel(256).0,
            consent_gate: tokio::sync::Mutex::new(()),
            publish: Mutex::new((None, false)),
        })
    }

    /// Hands the app the script's declarations with the host's own consent buttons
    /// ([`ai_consent::PREFIX`]) added: a consent card answers whether a script runs or not.
    fn declare(&self, mut declarations: BotHostDeclarations) {
        declarations
            .custom_id_prefixes
            .push(ai_consent::PREFIX.to_owned());
        self.account.declare_bot_host(declarations);
    }

    /// Holds `room` pending: no event reaches the script from it and no
    /// request of the script names it, until [`Self::release_room`].
    pub fn hold_room(&self, room: &str) {
        lock(&self.pending_rooms).insert(room.to_owned());
    }

    /// Ends [`Self::hold_room`] for `room`.
    pub fn release_room(&self, room: &str) {
        lock(&self.pending_rooms).remove(room);
        self.spaces_dirty.store(true, Ordering::Relaxed);
    }

    /// The bot leaves `space` itself: its `space_left` says `left`.
    pub fn note_leaving(&self, space: &str) {
        lock(&self.leaving).insert(space.to_owned());
        self.spaces_dirty.store(true, Ordering::Relaxed);
    }

    /// The scheduled jobs, for `status` and `bot crons`.
    pub fn schedules(&self) -> Value {
        lock(&self.schedules).list()
    }

    /// Whether `room` is held pending.
    pub fn is_room_pending(&self, room: &str) -> bool {
        lock(&self.pending_rooms).contains(room)
    }

    /// The rooms an add's join was cut off for.
    pub fn cut_offs(&self) -> &crate::cut_off::CutOffRooms {
        &self.cut_offs
    }

    /// Ends every cut-off watch and releases its room; the rooms stay noted
    /// for the next start, which watches them again.
    pub fn end_all_cut_off_watches(&self) {
        for room in self.cut_offs.stop() {
            self.release_room(&room);
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn account(&self) -> &Arc<dyn BotAccount> {
        &self.account
    }

    pub fn kv(&self) -> &KvStore {
        &self.kv
    }

    pub fn logs(&self) -> &LogRing {
        &self.logs
    }

    /// Starts (or restarts) the script `spec`.
    pub fn start(self: &Arc<Self>, spec: Spec) {
        let dir = spec.dir.clone();
        let tmp = spec.tmp.clone();
        self.logs.append(&format!("start {}", spec.program));
        let handle =
            supervisor::spawn(spec, self.limits.clone(), Arc::clone(self) as Arc<dyn Host>);
        if let Some(old) = lock(&self.running).replace(Running {
            handle,
            dir: dir.clone(),
            tmp,
        }) {
            old.handle.stop();
        }
        lock(&self.commands).clear();
        *lock(&self.declarations) = BotHostDeclarations::default();
        self.declare(BotHostDeclarations::default());
        self.apply_manifest_sync(&dir);
        self.listen_dirty.store(true, Ordering::Relaxed);
    }

    /// Hands one verified interaction to the host's consent card, or to the script when its
    /// handler is registered; without a script it is answered `host_unavailable` at once.
    pub(crate) async fn dispatch_interaction(&self, event: BotInteractionEvent) {
        if self.is_room_pending(&data_encoding::HEXLOWER.encode(event.room_id.as_bytes())) {
            return;
        }
        if let BotInteractionEventKind::Component {
            custom_id, message, ..
        } = &event.kind
            && custom_id.starts_with(ai_consent::PREFIX)
        {
            let message = data_encoding::HEXLOWER.encode(message.as_bytes());
            let answer = match Press::of(custom_id) {
                Some(press) => self.consent_press(&event, press, &message).await,
                None => BotReplyAnswer::Error(BotReplyError::UNKNOWN_METHOD),
            };
            let _ = self.account.reply_bot_interaction(
                event.room_id,
                event.sender,
                event.call_id,
                answer,
            );
            return;
        }
        if !declared(&lock(&self.declarations), &event.kind) {
            self.logs
                .append("[host] an interaction for a handler the script did not declare");
            // Answer at once instead of leaving the caller to time out.
            let _ = self.account.reply_bot_interaction(
                event.room_id,
                event.sender,
                event.call_id,
                BotReplyAnswer::Error(BotReplyError::UNKNOWN_METHOD),
            );
            return;
        }
        if !self.is_running() {
            let _ = self.account.reply_bot_interaction(
                event.room_id,
                event.sender,
                event.call_id,
                BotReplyAnswer::Error(BotReplyError::HOST_UNAVAILABLE),
            );
            return;
        }
        let event = interaction_event(&event);
        if let Some(running) = lock(&self.running).as_ref() {
            running.handle.send_event(event);
        }
    }

    pub fn stop(&self) {
        self.finish_stop(true);
    }

    /// C3a: a timed-out shutdown keeps the script's temporary folder for the operator.
    pub(crate) fn stop_without_tmp(&self) {
        self.finish_stop(false);
    }

    fn finish_stop(&self, clear_tmp: bool) {
        let running = lock(&self.running).take();
        if let Some(running) = &running {
            running.handle.stop();
            self.logs.append("stop");
        }
        *lock(&self.declarations) = BotHostDeclarations::default();
        self.declare(BotHostDeclarations::default());
        #[cfg(unix)]
        if let Some(run_as) = self.limits.run_as
            && let Err(error) = supervisor::kill_uid_processes(run_as)
        {
            self.logs
                .append(&format!("[host] the script user's processes: {error}"));
        }
        if clear_tmp
            && let Some(tmp) = running.as_ref().and_then(|running| running.tmp.as_ref())
            && let Err(error) = crate::files::clear_bot_tmp(tmp, self.limits.run_as)
        {
            self.logs
                .append(&format!("[host] the script's temporary files: {error}"));
        }
        lock(&self.commands).clear();
        let _ = lock(&self.schedules).flush();
        let _ = self.logs.flush();
    }

    /// C3a: last-resort kill after a shutdown wait timed out.
    pub fn force_kill_script(&self) {
        #[cfg(unix)]
        if let Some(run_as) = self.limits.run_as {
            if let Err(error) = supervisor::kill_uid_processes(run_as) {
                self.logs
                    .append(&format!("[host] the script user's processes: {error}"));
            }
            return;
        }
        let pid = lock(&self.running)
            .as_ref()
            .map_or(0, |running| running.handle.pid.load(Ordering::Relaxed));
        if pid != 0
            && let Err(error) = supervisor::force_kill(pid)
        {
            self.logs.append(&format!(
                "[host] could not kill the script (pid {pid}): {error}"
            ));
        }
    }

    /// C3: signals the running script's supervisor to stop, without taking its handle or
    /// clearing its temporary folder yet.
    pub fn request_stop(&self) {
        if let Some(running) = lock(&self.running).as_ref() {
            running.handle.stop();
        }
    }

    /// C3a: waits until the running supervisor confirms its child is dead, up to `timeout`.
    /// True when nothing is running or the confirmation arrived.
    pub async fn wait_stopped(&self, timeout: Duration) -> bool {
        let finished = lock(&self.running)
            .as_ref()
            .map(|running| running.handle.finished());
        match finished {
            Some(mut finished) => {
                if *finished.borrow() {
                    return true;
                }
                matches!(
                    tokio::time::timeout(timeout, finished.wait_for(|done| *done)).await,
                    Ok(Ok(_))
                )
            }
            None => true,
        }
    }

    pub fn is_running(&self) -> bool {
        lock(&self.running).is_some()
    }

    /// Starts, dropped events, and the request latency percentiles, for `status`.
    pub fn counters(&self) -> Value {
        let (starts, dropped) = lock(&self.running)
            .as_ref()
            .map_or((0, 0), |r| r.handle.counters());
        let latencies = lock(&self.latencies);
        json!({
            "running": lock(&self.running).is_some(),
            "starts": starts,
            "droppedEvents": dropped,
            "requests": latencies.len(),
            "p50Ms": percentile(&latencies, 0.50),
            "p95Ms": percentile(&latencies, 0.95),
            "stopFailures": self.stop_failures.load(std::sync::atomic::Ordering::Relaxed),
            "commands": lock(&self.commands).iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
            "interactions": host_status_json(&self.account.bot_host_status()),
        })
    }

    /// Reads changes and hands their events to the script until the account's changes end.
    pub async fn run_events(self: Arc<Self>) {
        // Ticks, `ready` and the Space lifecycle run beside the follower, in their own task, so
        // a beat never cuts a channel read short; aborted with this one.
        let _lifecycle = AbortOnDrop(tokio::spawn(Arc::clone(&self).run_lifecycle()));
        let mut changes = self.account.subscribe();
        let mut yapp_updates = self.account.subscribe_yapp_updates();
        // The consent card answers for the bot's whole life, a script or not. Interactions are
        // handled in order by one worker, off this loop (a consent press reads the presser's
        // standing first), through a bounded queue.
        let mut interactions = self.account.subscribe_bot_interactions();
        let (queue, mut queued) =
            tokio::sync::mpsc::channel::<BotInteractionEvent>(INTERACTION_QUEUE);
        let worker = Arc::clone(&self);
        tokio::spawn(async move {
            while let Some(event) = queued.recv().await {
                worker.dispatch_interaction(event).await;
            }
        });
        self.declare(lock(&self.declarations).clone());
        let mut source = EventSource::new(self.account.account_id());
        let spaces = self
            .account
            .call(AccountCall::Spaces)
            .await
            .ok()
            .and_then(|list| {
                Some(
                    list["spaces"]
                        .as_array()?
                        .iter()
                        .filter_map(|space| space["spaceId"].as_str().map(str::to_owned))
                        .collect(),
                )
            })
            .unwrap_or_default();
        source.prime(self.account.as_ref(), &spaces).await;
        self.refresh_listen().await;
        let mut yapp_serials = self.prime_yapps().await;
        self.primed.store(true, Ordering::Relaxed);
        let mut dirty_yapps: BTreeSet<String> = BTreeSet::new();
        // Yapps whose read did not finish, and whether notices were missed: both are taken up at
        // `yapp_retry_at`.
        let mut owed_yapps: BTreeSet<String> = BTreeSet::new();
        let mut missed_yapps = false;
        let mut yapp_rest = YAPP_RETRY;
        let mut yapp_retry_at = tokio::time::Instant::now();
        let mut polls = tokio::time::interval(Duration::from_secs(15));
        let mut publish = tokio::time::interval(Duration::from_secs(1));
        loop {
            if self.listen_dirty.swap(false, Ordering::Relaxed) {
                self.refresh_listen().await;
            }
            if !dirty_yapps.is_empty() {
                let batch = std::mem::take(&mut dirty_yapps);
                for instance in batch {
                    if self.dispatch_yapp(&instance, &mut yapp_serials).await {
                        owed_yapps.remove(&instance);
                        yapp_rest = YAPP_RETRY;
                    } else {
                        owed_yapps.insert(instance);
                        yapp_retry_at = tokio::time::Instant::now() + yapp_rest;
                    }
                    // A5: one read per instance at a time; a notice that arrives during the
                    // read becomes one more pass, never a queue of reads.
                    missed_yapps |= drain_yapp_notices(&mut yapp_updates, &mut dirty_yapps);
                }
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep_until(yapp_retry_at),
                    if missed_yapps || !owed_yapps.is_empty() =>
                {
                    yapp_rest = (yapp_rest * 2).min(YAPP_RETRY_MAX);
                    yapp_retry_at = tokio::time::Instant::now() + yapp_rest;
                    dirty_yapps.append(&mut owed_yapps);
                    if missed_yapps
                        && let Some(moved) = self.moved_yapps(&yapp_serials).await
                    {
                        missed_yapps = false;
                        dirty_yapps.extend(moved);
                    }
                    continue;
                }
                _ = publish.tick() => {
                    self.publish_pending_commands().await;
                    continue;
                }
                _ = polls.tick() => {
                    if !self.is_running() {
                        continue;
                    }
                    for event in source.close_due_polls(crate::events::now_ms()) {
                        self.dispatch(event);
                    }
                    continue;
                }
                // Only the wait for a batch races the other wake-ups; its reads run in the arm,
                // never cancelled half way (that dropped the batch's events). Host commands run
                // without a script, so there is no early return for a stopped one.
                batch = EventSource::next_batch(&mut changes) => {
                    let Some(batch) = batch else { return };
                    let routed = source.read_batch(self.account.as_ref(), &batch, None).await;
                    for event in routed {
                        if self.host_command(&event).await {
                            continue;
                        }
                        #[cfg(feature = "mcp")]
                        self.tap_mcp(&event);
                        if self.is_running() && self.typed_command_allowed(&event).await {
                            self.dispatch(event);
                        }
                    }
                }
                interaction = interactions.recv() => {
                    match interaction {
                        Ok(event) => {
                            if let Err(full) = queue.try_send(event) {
                                let event = full.into_inner();
                                self.logs
                                    .append("[host] the interaction queue is full: answered busy");
                                let _ = self.account.reply_bot_interaction(
                                    event.room_id,
                                    event.sender,
                                    event.call_id,
                                    BotReplyAnswer::Error(BotReplyError::HOST_UNAVAILABLE),
                                );
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                            // The dropped calls are gone from the channel: nothing to answer, so
                            // their callers time out; say so for the operator.
                            self.logs.append(&format!(
                                "[host] {missed} interactions were dropped unanswered (lagged)"
                            ));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
                notice = yapp_updates.recv() => {
                    match notice {
                        Ok(notice) => {
                            dirty_yapps.insert(
                                data_encoding::HEXLOWER.encode(&notice.instance));
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            missed_yapps = true;
                            yapp_retry_at = tokio::time::Instant::now();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                }
            }
        }
    }

    fn mono_ms(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Delivers due ticks, `ready` and the Space lifecycle events while the bot runs.
    async fn run_lifecycle(self: Arc<Self>) {
        let mut changes = self.account.subscribe();
        let own = self.account.account_id();
        let mut beat = tokio::time::interval(LIFECYCLE_BEAT);
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut beats = 0_u64;
        loop {
            let on_beat = tokio::select! {
                _ = beat.tick() => true,
                () = self.schedule_wake.notified() => false,
                change = changes.recv() => {
                    match change {
                        Ok(change) => {
                            if touches_spaces(&change, own.as_deref()) {
                                self.spaces_dirty.store(true, Ordering::Relaxed);
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            self.spaces_dirty.store(true, Ordering::Relaxed);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    }
                    false
                }
            };
            self.deliver_ticks();
            if !on_beat {
                continue;
            }
            beats += 1;
            if beats.is_multiple_of(SPACE_CHECK_BEATS) {
                self.spaces_dirty.store(true, Ordering::Relaxed);
            }
            // Without a script nothing reads the changes; its next hello reads a new baseline.
            if self.live.load(Ordering::Relaxed) && self.spaces_dirty.swap(false, Ordering::Relaxed)
            {
                self.check_spaces().await;
            }
            self.send_ready_when_due().await;
            if beats.is_multiple_of(SCHEDULE_WRITE_BEATS) {
                self.write_schedules().await;
            }
        }
    }

    /// Seals the schedules when they changed: the document is taken under the lock, written on
    /// a blocking thread without it.
    async fn write_schedules(&self) {
        let (dir, bytes) = {
            let mut schedules = lock(&self.schedules);
            let Some(dir) = schedules.dir().map(Path::to_path_buf) else {
                return;
            };
            let Some(bytes) = schedules.snapshot() else {
                return;
            };
            (dir, bytes)
        };
        let written =
            tokio::task::spawn_blocking(move || crate::schedule::write_snapshot(&dir, &bytes))
                .await;
        if !matches!(written, Ok(Ok(()))) {
            lock(&self.schedules).mark_dirty();
        }
    }

    /// Hands the running script the ticks that are due; one that does not fit its queue ends
    /// at once (the job is not left waiting for an answer).
    fn deliver_ticks(&self) {
        if !self.live.load(Ordering::Relaxed) {
            return;
        }
        let ticks = lock(&self.schedules).due(crate::events::now_ms(), self.mono_ms());
        if ticks.is_empty() {
            return;
        }
        let running = lock(&self.running);
        for tick in ticks {
            let sent = running
                .as_ref()
                .is_some_and(|running| running.handle.send_event(tick.event()));
            if !sent {
                lock(&self.schedules).ack(
                    &tick.name,
                    tick.tick,
                    Err("the script's event queue was full".into()),
                    self.mono_ms(),
                );
            }
        }
    }

    /// Reads the Space list and tells the script what was joined, synced or left.
    async fn check_spaces(&self) {
        let changes = {
            let mut tracker = self.spaces.lock().await;
            let Ok(list) = self.account.call(AccountCall::Spaces).await else {
                return;
            };
            let changes = tracker.diff(read_spaces(&list, |room| self.is_room_pending(room)));
            if tracker.unsettled() {
                // Look again at the next beat: a change counts once it holds.
                self.spaces_dirty.store(true, Ordering::Relaxed);
            }
            changes
        };
        for change in changes {
            let reason = match &change {
                SpaceChange::Left { space, .. } => Some(self.left_reason(space).await),
                _ => None,
            };
            if !self.live.load(Ordering::Relaxed) {
                continue;
            }
            if let Some(running) = lock(&self.running).as_ref() {
                running.handle.send_event(change.event(reason));
            }
        }
        let tracker = self.spaces.lock().await;
        lock(&self.leaving).retain(|space| tracker.contains(space));
    }

    /// Why the bot left `space`: it left itself, it is on the Space's ban list (when the bot
    /// may still read it), or it was removed.
    async fn left_reason(&self, space: &str) -> &'static str {
        if lock(&self.leaving).remove(space) {
            return "left";
        }
        let own = self.account.account_id();
        let banned = self
            .account
            .call(AccountCall::Bans {
                space: space.to_owned(),
            })
            .await
            .ok()
            .is_some_and(|bans| {
                bans["bans"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|ban| own.is_some() && ban["accountId"].as_str() == own.as_deref())
            });
        if banned { "banned" } else { "removed" }
    }

    /// Sends the running script its `ready` once events are live and the network is up, or
    /// [`READY_WAIT`] after its hello without the network.
    async fn send_ready_when_due(&self) {
        let Some(since) = *lock(&self.ready_since) else {
            return;
        };
        if !self.live.load(Ordering::Relaxed) || !self.primed.load(Ordering::Relaxed) {
            return;
        }
        let online = self
            .account
            .call(AccountCall::Status)
            .await
            .ok()
            .is_some_and(|status| status["network"]["state"] == "full");
        if !online && since.elapsed() < READY_WAIT {
            return;
        }
        {
            let mut owed = lock(&self.ready_since);
            if *owed != Some(since) {
                // The script restarted meanwhile; its own run is owed its own `ready`.
                return;
            }
            *owed = None;
        }
        let (spaces, syncing) = self.spaces.lock().await.summary();
        let event = protocol::event(
            "ready",
            json!({"spaces": spaces, "syncing": syncing, "online": online}),
        );
        if let Some(running) = lock(&self.running).as_ref() {
            running.handle.send_event(event);
        }
    }

    /// The last local serial of every channel Yapp this device holds: the point a bot's
    /// `yapp_update` events start from (it sees what happens after it starts).
    async fn prime_yapps(&self) -> BTreeMap<String, u64> {
        self.yapp_heads().await.unwrap_or_default()
    }

    /// The last local serial of every channel Yapp this device holds; `None` when the account
    /// did not answer.
    async fn yapp_heads(&self) -> Option<BTreeMap<String, u64>> {
        let answer = self.account.call(AccountCall::Yapps).await.ok()?;
        Some(
            answer["yapps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|yapp| {
                    Some((
                        yapp["instance"].as_str()?.to_owned(),
                        yapp["serial"].as_u64()?,
                    ))
                })
                .collect(),
        )
    }

    /// The Yapps with updates past what this bot saw.
    async fn moved_yapps(&self, seen: &BTreeMap<String, u64>) -> Option<Vec<String>> {
        let heads = self.yapp_heads().await?;
        Some(
            heads
                .into_iter()
                .filter(|(instance, head)| seen.get(instance).is_none_or(|seen| seen < head))
                .map(|(instance, _)| instance)
                .collect(),
        )
    }

    /// Reads the updates of `instance` past what this bot saw and hands them to the script.
    /// False when the rest waits.
    async fn dispatch_yapp(&self, instance: &str, seen: &mut BTreeMap<String, u64>) -> bool {
        self.is_running()
            && self
                .read_yapp(instance, seen, &mut |event| self.offer_yapp_event(event))
                .await
    }

    /// Hands one Yapp event to the script, unless it is none of its business: the bot's own, one
    /// of a Space still pending, or one its filter leaves out. False when the script cannot take
    /// it now.
    fn offer_yapp_event(&self, routed: Routed) -> bool {
        let own = self.account.account_id();
        if (routed.actor.is_some() && routed.actor == own)
            || self.is_room_pending(&routed.space)
            || !self.allows(&routed.event)
        {
            return true;
        }
        lock(&self.running)
            .as_ref()
            .is_some_and(|running| running.handle.offer_event(routed.event))
    }

    /// Reads `instance` past the cursor, a page at a time, oldest first, and hands each event to
    /// `offer`. The cursor moves over an event once it is taken, and over a row that is none (a
    /// carried state, an unsafe payload), so a burst loses nothing. False when an event was not
    /// taken or the account did not answer: the read goes on from the cursor later.
    async fn read_yapp(
        &self,
        instance: &str,
        seen: &mut BTreeMap<String, u64>,
        offer: &mut (dyn FnMut(Routed) -> bool + Send),
    ) -> bool {
        loop {
            let after = seen.get(instance).copied().unwrap_or(0);
            let answer = match self
                .call(AccountCall::YappUpdates {
                    instance: instance.to_owned(),
                    after_serial: after,
                    limit: MAX_YAPP_UPDATES,
                })
                .await
            {
                Ok(answer) => answer,
                // A DM instance, or one no longer held, is not this bot's to read.
                Err(refusal)
                    if matches!(refusal.code, ErrorCode::NotFound | ErrorCode::Forbidden) =>
                {
                    return true;
                }
                Err(refusal) => {
                    self.logs
                        .append(&format!("yapp {instance}: {}", refusal.message));
                    return false;
                }
            };
            let space = answer["space"].as_str().unwrap_or_default().to_owned();
            let channel = answer["channel"].as_str().unwrap_or_default().to_owned();
            let updates = answer["updates"].as_array().cloned().unwrap_or_default();
            // A1 residue: advance by the last raw page row, even when every row was filtered.
            let page_last = answer["page_last_serial"]
                .as_u64()
                .unwrap_or(after)
                .max(after);
            let page_rows = answer["page_rows"].as_u64().unwrap_or(updates.len() as u64);
            let latest = answer["latest_serial"].as_u64().unwrap_or(after).max(after);
            // A3: a revoked channel access stops its Yapp events; the cursor still advances.
            match self.can_read_channel(&space, &channel).await {
                Some(true) => {}
                Some(false) => {
                    seen.insert(instance.to_owned(), latest);
                    return true;
                }
                None => return false,
            }
            for update in &updates {
                let local = update["local_serial"].as_u64();
                if let Some(payload) = update.get("payload") {
                    if protocol::safe_json(payload, 0) {
                        let mut event = protocol::event(
                            "yapp_update",
                            json!({
                                "instance": instance,
                                "channel": channel,
                                "sender": update["sender"],
                                "sender_addr": update["sender_addr"],
                                "payload": payload,
                                "serial": update["local_serial"],
                                "author_serial": update["serial"],
                            }),
                        );
                        event["space"] = json!(space);
                        if !offer(Routed {
                            space: space.clone(),
                            actor: update["sender"].as_str().map(str::to_owned),
                            text: None,
                            event,
                        }) {
                            return false;
                        }
                    } else {
                        self.logs
                            .append(&format!("yapp {instance}: dropped an unsafe payload"));
                    }
                }
                if let Some(local) = local {
                    let cursor = seen.entry(instance.to_owned()).or_insert(after);
                    *cursor = (*cursor).max(local);
                }
            }
            let cursor = seen.entry(instance.to_owned()).or_insert(after);
            *cursor = (*cursor).max(page_last);
            if *cursor <= after {
                *cursor = latest;
                return true;
            }
            if page_rows < MAX_YAPP_UPDATES as u64 {
                return true;
            }
        }
    }

    /// A3: whether the bot may read `channel` now; `None` when the account did not answer.
    async fn can_read_channel(&self, space: &str, channel: &str) -> Option<bool> {
        let channels = match self
            .call(AccountCall::Channels {
                space: space.to_owned(),
            })
            .await
        {
            Ok(channels) => channels,
            // The bot is no member of the Space any more.
            Err(refusal) if matches!(refusal.code, ErrorCode::NotFound | ErrorCode::Forbidden) => {
                return Some(false);
            }
            Err(_) => return None,
        };
        Some(
            channels["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|row| row["channelId"].as_str() == Some(channel)),
        )
    }

    /// Applies the manifest's `listen` at once for what needs no lookup: its event names and
    /// channel ids. With channel names the channel set starts empty until [`Self::refresh_listen`]
    /// resolves them, so an event never leaks through the moment a script starts.
    fn apply_manifest_sync(&self, dir: &Path) {
        let Ok(manifest) = package::read_manifest(dir) else {
            *lock(&self.subscription) = Subscription::default();
            return;
        };
        let Some(listen) = manifest.listen else {
            *lock(&self.subscription) = Subscription::default();
            return;
        };
        let events = if listen.events.is_empty() {
            None
        } else {
            let mut known = BTreeSet::new();
            for event in &listen.events {
                if let Some(event) = protocol::canonical_event(event) {
                    known.insert(event.to_owned());
                }
            }
            Some(known)
        };
        let mut channels = BTreeSet::new();
        for channel in &listen.channels {
            if hex_id(channel) {
                channels.insert(channel.to_ascii_lowercase());
            }
        }
        *lock(&self.subscription) = Subscription {
            channels: (!listen.channels.is_empty()).then_some(channels),
            events,
        };
    }

    /// Replaces the filter from the running script's manifest (`listen`), when it has one.
    async fn refresh_listen(&self) {
        let Some(dir) = self.dir() else {
            return;
        };
        let Ok(manifest) = package::read_manifest(&dir) else {
            *lock(&self.subscription) = Subscription::default();
            return;
        };
        let Some(listen) = manifest.listen else {
            *lock(&self.subscription) = Subscription::default();
            return;
        };
        match self
            .resolve_subscription(&listen.channels, &listen.events, false)
            .await
        {
            Ok(subscription) => *lock(&self.subscription) = subscription,
            Err(refusal) => self
                .logs
                .append(&format!("manifest listen ignored: {}", refusal.message)),
        }
    }

    /// The filter a set of channel ids or names and event names names, or why it does not.
    /// `strict` refuses an unknown channel name (a runtime `subscribe`); a manifest's name
    /// that no longer exists is skipped instead.
    async fn resolve_subscription(
        &self,
        channels: &[String],
        events: &[String],
        strict: bool,
    ) -> Result<Subscription, Refusal> {
        let events = if events.is_empty() {
            None
        } else {
            let mut known = BTreeSet::new();
            for event in events {
                let Some(event) = protocol::canonical_event(event) else {
                    return Err(Refusal::invalid(format!("unknown event {event:?}")));
                };
                known.insert(event.to_owned());
            }
            Some(known)
        };
        let channels = if channels.is_empty() {
            None
        } else {
            let mut ids = BTreeSet::new();
            let mut names = Vec::new();
            for channel in channels {
                if hex_id(channel) {
                    ids.insert(channel.to_ascii_lowercase());
                } else if package::valid_listen_text(channel) {
                    names.push(channel.clone());
                } else {
                    return Err(Refusal::invalid(format!("bad channel filter {channel:?}")));
                }
            }
            if !names.is_empty() {
                let resolved = self.channel_names().await?;
                for name in names {
                    match resolved.get(&name) {
                        Some(found) => ids.extend(found.iter().cloned()),
                        None if strict => {
                            return Err(Refusal::invalid(format!("no channel named {name:?}")));
                        }
                        None => self
                            .logs
                            .append(&format!("listen: no channel named {name:?}")),
                    }
                }
            }
            Some(ids)
        };
        Ok(Subscription { channels, events })
    }

    /// Every readable channel's name, by id, across the Spaces the bot is in.
    async fn channel_names(&self) -> Result<BTreeMap<String, Vec<String>>, Refusal> {
        let mut names: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let spaces = self.call(AccountCall::Spaces).await?;
        for space in spaces["spaces"].as_array().into_iter().flatten() {
            let Some(space) = space["spaceId"].as_str() else {
                continue;
            };
            let channels = self
                .call(AccountCall::Channels {
                    space: space.to_owned(),
                })
                .await?;
            for channel in channels["channels"].as_array().into_iter().flatten() {
                let (Some(id), Some(name)) =
                    (channel["channelId"].as_str(), channel["name"].as_str())
                else {
                    continue;
                };
                names
                    .entry(name.to_owned())
                    .or_default()
                    .push(id.to_owned());
            }
        }
        Ok(names)
    }

    /// Hands `routed` to the script: a new message naming a registered slash command arrives
    /// as `command`, everything else as it is.
    pub fn dispatch(&self, routed: Routed) {
        let own = self.account.account_id();
        if routed.actor.is_some() && routed.actor == own {
            return;
        }
        if self.is_room_pending(&routed.space) {
            return;
        }
        let running = lock(&self.running);
        let Some(running) = running.as_ref() else {
            return;
        };
        let invocation = invoked(&routed);
        let commands = lock(&self.commands).clone();
        let registered = invocation
            .as_ref()
            .and_then(|(name, args)| Some((commands.iter().find(|c| &c.name == name)?, args)));
        let Some((registered, args)) = registered else {
            if self.allows(&routed.event) {
                running.handle.send_event(routed.event);
            }
            return;
        };
        let mut event = routed.event;
        event["event"] = json!("command");
        event["name"] = json!(registered.name);
        event["args"] = json!(args);
        event["invoker"] = event["message"]["author"].clone();
        match protocol::parse_invocation(registered, args) {
            Ok(options) => event["options"] = Value::Object(options),
            Err(reason) => {
                event["options"] = json!({});
                event["invalid"] = json!(reason);
            }
        }
        if !self.allows(&event) {
            return;
        }
        if let (Some(id), Some(invoker)) = (
            event["message"]["id"].as_str(),
            event["invoker"]["account"].as_str(),
        ) {
            let mut invocations = lock(&self.invocations);
            if invocations.len() >= INVOCATIONS {
                invocations.pop_front();
            }
            invocations.push_back((id.to_owned(), invoker.to_owned()));
        }
        running.handle.send_event(event);
    }

    /// Whether a typed invocation may reach the script: a command the script marked `admin`
    /// only from the Space's owner or an Admin (the same check [`Self::run_command`] makes).
    async fn typed_command_allowed(&self, routed: &Routed) -> bool {
        let Some((name, _)) = invoked(routed) else {
            return true;
        };
        let admin = lock(&self.commands)
            .iter()
            .any(|command| command.name == name && command.admin);
        if !admin {
            return true;
        }
        let Some(actor) = routed.actor.as_deref() else {
            return false;
        };
        let key = (routed.space.clone(), actor.to_owned());
        let cached = lock(&self.standings)
            .get(&key)
            .filter(|(at, _)| at.elapsed() < STANDING_TTL)
            .map(|(_, allowed)| *allowed);
        let allowed = match cached {
            Some(allowed) => allowed,
            None => {
                let allowed = self.standing(&routed.space, actor).await.1;
                let mut standings = lock(&self.standings);
                standings.retain(|_, (at, _)| at.elapsed() < STANDING_TTL);
                standings.insert(key, (Instant::now(), allowed));
                allowed
            }
        };
        if !allowed {
            self.logs.append(&format!(
                "[host] /{name} is for the Space owner and Admins: a member's invocation was dropped"
            ));
        }
        allowed
    }

    /// The script's registered commands now (empty while no script runs).
    #[must_use]
    pub fn commands(&self) -> Vec<SlashCommand> {
        lock(&self.commands).clone()
    }

    /// Runs one of the script's commands on behalf of the member who asked for it in the message
    /// `dto` (docs/bots-ai-agent.md, `run_command`). The asking message stands in for the typed
    /// invocation: its author is the invoker and the script gets the same `command` event a typed
    /// one gives, with `via: "ai"`; a command marked `admin` is never run this way (it must be
    /// typed). The caller checked consent, channel, age, mention and the command's name.
    #[cfg(feature = "mcp")]
    pub(crate) async fn run_command(
        &self,
        space: &str,
        channel: &str,
        dto: &Value,
        author_name: &str,
        command: &str,
    ) -> Result<Value, Refusal> {
        if self.is_room_pending(space) {
            return Err(Refusal::new(ErrorCode::NotFound, "no such Space"));
        }
        let author = dto["authorAccountId"]
            .as_str()
            .filter(|author| !author.is_empty())
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no such message"))?;
        let text = command.trim();
        let text = if text.starts_with('/') {
            text.to_owned()
        } else {
            format!("/{text}")
        };
        let (name, args) =
            invocation(&text).ok_or_else(|| Refusal::invalid("command is `/name args`"))?;
        if name == ai_consent::AI_OFF || name == ai_consent::AI_STATUS {
            return Err(Refusal::new(
                ErrorCode::Forbidden,
                "the host's own commands are for members to type",
            ));
        }
        let registered = lock(&self.commands)
            .iter()
            .find(|registered| registered.name == name)
            .cloned()
            .ok_or_else(|| {
                Refusal::invalid(format!("/{name} is not one of this bot's commands"))
            })?;
        let options = protocol::parse_invocation(&registered, &args)
            .map_err(|reason| Refusal::invalid(format!("/{name}: {reason}")))?;
        if registered.admin {
            // Owner and Admin commands are typed, never run for someone by the AI.
            return Err(Refusal::new(
                ErrorCode::Forbidden,
                format!("/{name} is an owner and Admin command: it must be typed"),
            ));
        }
        let own = self.account.account_id();
        let mut event = protocol::event(
            "command",
            json!({
                "channel": channel,
                "thread": dto["threadId"],
                "mentions": crate::events::mentions(dto),
                "mentions_bot": crate::events::mentions_bot(dto, own.as_deref()),
                "message": crate::events::message(dto, author_name, own.as_deref()),
            }),
        );
        event["space"] = json!(space);
        event["name"] = json!(registered.name);
        event["args"] = json!(args);
        event["options"] = Value::Object(options);
        event["invoker"] = event["message"]["author"].clone();
        event["via"] = json!("ai");
        if !self.allows(&event) {
            return Err(Refusal::new(
                ErrorCode::NotFound,
                "the script does not listen to commands in this channel",
            ));
        }
        let running = lock(&self.running);
        let running = running
            .as_ref()
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "the bot's script is not running"))?;
        if let Some(id) = event["message"]["id"].as_str() {
            let mut invocations = lock(&self.invocations);
            if invocations.len() >= INVOCATIONS {
                invocations.pop_front();
            }
            invocations.push_back((id.to_owned(), author.to_owned()));
        }
        if !running.handle.send_event(event) {
            return Err(Refusal::new(
                ErrorCode::RateLimited,
                "the script's event queue is full; retry later",
            ));
        }
        Ok(json!({"status": "sent", "command": registered.name, "invoker": author}))
    }

    /// Attaches a stand-in script whose events a test reads.
    #[cfg(all(test, feature = "mcp"))]
    pub(crate) fn attach_test_script(&self) -> tokio::sync::mpsc::Receiver<Value> {
        let (handle, events) = supervisor::detached_handle();
        *lock(&self.running) = Some(Running {
            handle,
            dir: self.account.data_dir(),
            tmp: None,
        });
        events
    }

    /// Whether the running script's filter wants `event`.
    fn allows(&self, event: &Value) -> bool {
        let name = event["event"].as_str().unwrap_or_default();
        lock(&self.subscription).allows(name, event)
    }

    fn invoker(&self, message: &str) -> Option<String> {
        lock(&self.invocations)
            .iter()
            .rev()
            .find(|(id, _)| id == message)
            .map(|(_, invoker)| invoker.clone())
    }

    fn dir(&self) -> Option<PathBuf> {
        lock(&self.running)
            .as_ref()
            .map(|running| running.dir.clone())
    }

    pub(crate) async fn call(&self, call: AccountCall) -> Result<Value, Refusal> {
        self.account.call(call).await.map_err(refused)
    }

    /// Sends `files` (paths the caller already checked) as the bot into a channel, with an
    /// optional caption: the MCP `send_file`, which needs no running script. A room not yet
    /// verified for the bot is refused, as for a script's send.
    pub(crate) async fn send_files(
        &self,
        space: &str,
        channel: &str,
        thread: Option<String>,
        text: String,
        files: Vec<PathBuf>,
    ) -> Result<Value, Refusal> {
        if self.is_room_pending(space) {
            return Err(Refusal::new(
                ErrorCode::Forbidden,
                "this room is not verified for the bot yet",
            ));
        }
        let sent = self
            .call(AccountCall::Send {
                space: space.to_owned(),
                channel: channel.to_owned(),
                thread,
                text,
                reply_to: None,
                files,
                sticker: None,
                rich: ScopedBotRich::default(),
            })
            .await?;
        Ok(json!({"message_id": sent["message_id"]}))
    }

    /// The app's own id of the message created by `id`.
    async fn message_id(&self, space: &str, channel: &str, id: &str) -> Result<String, Refusal> {
        let around = self
            .call(AccountCall::MessageAround {
                space: space.to_owned(),
                channel: channel.to_owned(),
                id: id.to_owned(),
                radius: 1,
            })
            .await?;
        around["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["createOperationId"].as_str() == Some(id))
            .and_then(|m| m["messageId"].as_str().map(str::to_owned))
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no such message"))
    }

    fn kv_refused(&self, error: KvError) -> Refusal {
        match error {
            KvError::Quota => Refusal::new(
                ErrorCode::Quota,
                format!(
                    "the bot's store is full ({} bytes); its operator can raise the limit",
                    self.kv.limit().unwrap_or(u64::MAX)
                ),
            ),
            KvError::Unwritable => Refusal::new(
                ErrorCode::Quota,
                "the bot's store could not be written (the disk may be full)",
            ),
            KvError::Invalid(reason) => Refusal::invalid(reason),
        }
    }

    pub(crate) async fn execute(&self, kind: &str, body: Value) -> Result<Value, Refusal> {
        if body["space"]
            .as_str()
            .is_some_and(|space| self.is_room_pending(space))
        {
            return Err(Refusal::new(
                ErrorCode::Forbidden,
                "this room is not verified for the bot yet",
            ));
        }
        // The consent cards are the host's: a script never shows one (T8), and never edits,
        // deletes or reacts to one, current or earlier, so it cannot rewrite or hide a decision.
        if matches!(
            kind,
            "edit_message" | "delete_message" | "react" | "unreact"
        ) && body["message_id"]
            .as_str()
            .is_some_and(|message| self.consents.is_card(message))
        {
            return Err(Refusal::new(
                ErrorCode::Forbidden,
                "this message is the host's AI consent card",
            ));
        }
        if matches!(kind, "send_message" | "edit_message")
            && ai_consent::names_reserved(&body["components"])
        {
            return Err(Refusal::invalid(format!(
                "custom ids starting {} are the host's",
                ai_consent::PREFIX
            )));
        }
        match kind {
            "send_message" => {
                let text_body = body["text"].as_str().unwrap_or_default().to_owned();
                if body["ephemeral"] == true {
                    let invocation = text(&body, "reply_to")?;
                    let invoker = self.invoker(invocation).ok_or_else(|| {
                        Refusal::invalid("an ephemeral reply answers a recent command invocation")
                    })?;
                    self.call(AccountCall::SendDirect {
                        account: invoker,
                        text: text_body,
                    })
                    .await?;
                    return Ok(json!({"message_id": Value::Null, "ephemeral": true}));
                }
                let dir = self.dir().unwrap_or_default();
                let files = body["files"]
                    .as_array()
                    .map(|files| {
                        if files.len() > MAX_FILES {
                            return Err(Refusal::invalid(format!("at most {MAX_FILES} files")));
                        }
                        files
                            .iter()
                            .map(|f| bot_file(&dir, f.as_str().unwrap_or_default()))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let sticker = match &body["sticker"] {
                    Value::Null => None,
                    sticker if sticker["pack"] == "space" => Some(text(sticker, "id")?.to_owned()),
                    _ => {
                        return Err(Refusal::invalid(
                            "a sticker is {\"pack\":\"space\",\"id\":...}",
                        ));
                    }
                };
                let rich = ScopedBotRich {
                    embeds: protocol::parse_embeds(&body, "embeds", files.len())
                        .map_err(Refusal::invalid)?,
                    components: protocol::parse_components(&body, "components")
                        .map_err(Refusal::invalid)?,
                };
                if text_body.is_empty()
                    && files.is_empty()
                    && sticker.is_none()
                    && rich.embeds.is_none()
                    && rich.components.is_none()
                {
                    return Err(Refusal::invalid("nothing to send"));
                }
                let sent = self
                    .call(AccountCall::Send {
                        space: text(&body, "space")?.to_owned(),
                        channel: text(&body, "channel")?.to_owned(),
                        thread: optional(&body, "thread"),
                        text: text_body,
                        reply_to: optional(&body, "reply_to"),
                        files,
                        sticker,
                        rich,
                    })
                    .await?;
                Ok(json!({"message_id": sent["message_id"]}))
            }
            "edit_message" => {
                // An edit replaces the message's cards; its thumbnails name the attachments
                // the message already shows, checked by the account's own edit.
                let rich = ScopedBotRich {
                    embeds: protocol::parse_embeds(&body, "embeds", usize::from(u8::MAX) + 1)
                        .map_err(Refusal::invalid)?,
                    components: protocol::parse_components(&body, "components")
                        .map_err(Refusal::invalid)?,
                };
                self.call(AccountCall::Edit {
                    space: text(&body, "space")?.to_owned(),
                    channel: text(&body, "channel")?.to_owned(),
                    id: text(&body, "message_id")?.to_owned(),
                    text: text(&body, "text")?.to_owned(),
                    rich,
                })
                .await?;
                Ok(json!({}))
            }
            "delete_message" => {
                self.call(AccountCall::Delete {
                    space: text(&body, "space")?.to_owned(),
                    channel: text(&body, "channel")?.to_owned(),
                    id: text(&body, "message_id")?.to_owned(),
                })
                .await?;
                Ok(json!({}))
            }
            "react" | "unreact" => {
                let (space, channel) = (text(&body, "space")?, text(&body, "channel")?);
                let message = self
                    .message_id(space, channel, text(&body, "message_id")?)
                    .await?;
                self.call(AccountCall::React {
                    space: space.to_owned(),
                    channel: channel.to_owned(),
                    message_id: message,
                    emoji: text(&body, "emoji")?.to_owned(),
                    present: kind == "react",
                })
                .await?;
                Ok(json!({}))
            }
            "create_thread" => {
                let created = self
                    .call(AccountCall::CreateThread {
                        space: text(&body, "space")?.to_owned(),
                        channel: text(&body, "channel")?.to_owned(),
                        title: text(&body, "title")?.to_owned(),
                        anchor: optional(&body, "anchor"),
                        text: body["text"].as_str().unwrap_or_default().to_owned(),
                    })
                    .await?;
                Ok(json!({"thread": created["thread"]}))
            }
            "send_yapp" => {
                let dir = self
                    .dir()
                    .ok_or_else(|| Refusal::new(ErrorCode::Internal, "the bot is not running"))?;
                let yapp = yapp_source(&dir, text(&body, "yapp")?)?;
                let title = optional(&body, "title")
                    .map(|title| {
                        if title.chars().count() > 80 || title.chars().any(char::is_control) {
                            Err(Refusal::invalid("title is at most 80 plain characters"))
                        } else {
                            Ok(title)
                        }
                    })
                    .transpose()?;
                let sent = self
                    .call(AccountCall::SendYapp {
                        space: text(&body, "space")?.to_owned(),
                        channel: text(&body, "channel")?.to_owned(),
                        yapp,
                        title,
                    })
                    .await?;
                // `self_addr`: the bot's own keyed address in the instance, as members' updates
                // name their senders (`sender_addr`); a bot tells its own updates and seat by it.
                Ok(
                    json!({"instance": sent["instance"], "message_id": sent["message_id"],
                    "self_addr": sent["self_addr"]}),
                )
            }
            "update_yapp" => {
                let payload = body
                    .get("payload")
                    .ok_or_else(|| Refusal::invalid("payload is required"))?;
                if !protocol::safe_json(payload, 0) {
                    return Err(Refusal::invalid(
                        "payload holds a forbidden key or is too deep",
                    ));
                }
                let payload = serde_json::to_string(payload)
                    .map_err(|error| Refusal::invalid(format!("payload: {error}")))?;
                if payload.len() > WEBXDC_MAX_UPDATE_BYTES {
                    return Err(Refusal::invalid(format!(
                        "payload is over {WEBXDC_MAX_UPDATE_BYTES} bytes"
                    )));
                }
                let summary = update_summary(
                    body.get("payload")
                        .ok_or_else(|| Refusal::invalid("payload is required"))?,
                );
                self.call(AccountCall::UpdateYapp {
                    instance: text(&body, "instance")?.to_owned(),
                    payload,
                    summary,
                })
                .await?;
                Ok(json!({}))
            }
            "send_poll" => {
                let question = text(&body, "question")?;
                if question.chars().count() > hub_core::direct_message::POLL_QUESTION_CHARS
                    || question.chars().any(char::is_control)
                {
                    return Err(Refusal::invalid("question is too long or not plain text"));
                }
                let options = body["options"]
                    .as_array()
                    .ok_or_else(|| Refusal::invalid("options is required"))?;
                if !(hub_core::direct_message::POLL_MIN_OPTIONS
                    ..=hub_core::direct_message::POLL_OPTIONS)
                    .contains(&options.len())
                {
                    return Err(Refusal::invalid("a poll has 2 to 10 options"));
                }
                let mut cleaned = Vec::with_capacity(options.len());
                for option in options {
                    let option = option
                        .as_str()
                        .filter(|option| {
                            !option.is_empty()
                                && option.chars().count()
                                    <= hub_core::direct_message::POLL_OPTION_CHARS
                                && !option.chars().any(char::is_control)
                        })
                        .ok_or_else(|| Refusal::invalid("bad poll option"))?;
                    cleaned.push(option.to_owned());
                }
                let duration = body["duration_s"]
                    .as_u64()
                    .filter(|seconds| (1..=MAX_POLL_SECONDS).contains(seconds))
                    .ok_or_else(|| Refusal::invalid("duration_s is out of range"))?;
                let poll = self
                    .call(AccountCall::SendPoll {
                        space: text(&body, "space")?.to_owned(),
                        channel: text(&body, "channel")?.to_owned(),
                        question: question.to_owned(),
                        options: cleaned,
                        multiple: body["multi"].as_bool().unwrap_or(false),
                        duration_s: duration,
                    })
                    .await?;
                Ok(json!({"poll": poll["poll"], "message_id": poll["message_id"]}))
            }
            "subscribe" => {
                let list = |field: &str| -> Result<Vec<String>, Refusal> {
                    match body.get(field) {
                        None | Some(Value::Null) => Ok(Vec::new()),
                        Some(Value::Array(values)) => values
                            .iter()
                            .map(|value| {
                                value.as_str().map(str::to_owned).ok_or_else(|| {
                                    Refusal::invalid(format!("{field} must name strings"))
                                })
                            })
                            .collect(),
                        _ => Err(Refusal::invalid(format!("{field} must be an array"))),
                    }
                };
                let channels = list("channels")?;
                let events = list("events")?;
                let subscription = self.resolve_subscription(&channels, &events, true).await?;
                let answer = json!({
                    "channels": subscription.channels.as_ref().map(BTreeSet::len),
                    "events": subscription.events.as_ref().map(BTreeSet::len),
                });
                *lock(&self.subscription) = subscription;
                Ok(answer)
            }
            "timeout" => {
                let seconds = body["seconds"]
                    .as_u64()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| Refusal::invalid("seconds is required"))?;
                self.call(AccountCall::TimeOut {
                    space: text(&body, "space")?.to_owned(),
                    account: text(&body, "account")?.to_owned(),
                    duration_ms: timeout_ms(seconds),
                })
                .await?;
                Ok(json!({"seconds": timeout_ms(seconds) / 1000}))
            }
            "kick" | "ban" => {
                let (space, account) = (
                    text(&body, "space")?.to_owned(),
                    text(&body, "account")?.to_owned(),
                );
                self.call(if kind == "kick" {
                    AccountCall::Kick { space, account }
                } else {
                    AccountCall::Ban { space, account }
                })
                .await?;
                Ok(json!({}))
            }
            "register_commands" => {
                let commands: Vec<SlashCommand> = serde_json::from_value(body["commands"].clone())
                    .map_err(|e| Refusal::invalid(format!("commands: {e}")))?;
                protocol::validate_commands(&commands).map_err(Refusal::invalid)?;
                if let Some(reserved) = commands.iter().find(|command| {
                    command.name == ai_consent::AI_OFF || command.name == ai_consent::AI_STATUS
                }) {
                    return Err(Refusal::invalid(format!(
                        "/{} is the host's command",
                        reserved.name
                    )));
                }
                let count = commands.len();
                *lock(&self.commands) = commands;
                // The script answers its commands by text whether or not the list is published.
                if let Err(refusal) = self.request_publish().await {
                    self.logs.append(&format!(
                        "[host] the command list was not published: {}",
                        refusal.message
                    ));
                }
                Ok(json!({"registered": count}))
            }
            "set_profile" => {
                self.call(AccountCall::SetProfile {
                    name: optional(&body, "name"),
                    about: body["about"].as_str().map(str::to_owned),
                    avatar_png: None,
                })
                .await?;
                Ok(json!({}))
            }
            "list_members" => {
                let limit = body["limit"]
                    .as_u64()
                    .unwrap_or(100)
                    .clamp(1, MAX_MEMBERS_PAGE);
                let page = self
                    .call(AccountCall::MembersPage {
                        space: text(&body, "space")?.to_owned(),
                        after: optional(&body, "after"),
                        limit: usize::try_from(limit).unwrap_or(100),
                    })
                    .await?;
                let members: Vec<Value> = page["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| {
                        json!({"account": m["accountId"], "name": m["displayName"],
                            "owner": m["isOwner"], "admin": m["isAdmin"], "roles": m["roleIds"]})
                    })
                    .collect();
                Ok(json!({"members": members, "next": page["next"]}))
            }
            "get_member" => {
                let (space, account) = (text(&body, "space")?, text(&body, "account")?);
                if !hex_id(account) {
                    return Err(Refusal::invalid("account is a 64-character hex id"));
                }
                let found = self
                    .call(AccountCall::MembersById {
                        space: space.to_owned(),
                        accounts: vec![account.to_owned()],
                    })
                    .await?;
                let m = found["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|m| m["accountId"].as_str() == Some(account))
                    .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no such member"))?;
                Ok(
                    json!({"member": {"account": account, "name": m["displayName"],
                    "owner": m["isOwner"] == true, "admin": m["isAdmin"] == true,
                    "roles": m["roleIds"].as_array().cloned().unwrap_or_default(),
                    "bot": m["automated"] == true}}),
                )
            }
            "get_message" => {
                let (space, channel, id) = (
                    text(&body, "space")?,
                    text(&body, "channel")?,
                    text(&body, "message_id")?,
                );
                let around = self
                    .call(AccountCall::MessageAround {
                        space: space.to_owned(),
                        channel: channel.to_owned(),
                        id: id.to_owned(),
                        radius: 1,
                    })
                    .await?;
                let dto = around["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|m| m["createOperationId"].as_str() == Some(id))
                    .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no such message"))?;
                let author = dto["authorAccountId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let name = self
                    .call(AccountCall::MembersById {
                        space: space.to_owned(),
                        accounts: vec![author],
                    })
                    .await
                    .ok()
                    .and_then(|m| m["members"][0]["displayName"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                Ok(
                    json!({"message": crate::events::message(dto, &name, self.account.account_id().as_deref())}),
                )
            }
            "kv_get" => {
                let value = self
                    .kv
                    .get(text(&body, "key")?)
                    .map_err(|e| self.kv_refused(e))?;
                Ok(json!({"value": value}))
            }
            "kv_set" => {
                if body.get("value").is_none() {
                    return Err(Refusal::invalid("value is required"));
                }
                self.kv
                    .set(text(&body, "key")?, body["value"].clone())
                    .map_err(|e| self.kv_refused(e))?;
                Ok(json!({}))
            }
            "kv_delete" => {
                let deleted = self
                    .kv
                    .delete(text(&body, "key")?)
                    .map_err(|e| self.kv_refused(e))?;
                Ok(json!({"deleted": deleted}))
            }
            "kv_list" => {
                let limit = body["limit"].as_u64().unwrap_or(100);
                let (keys, next) = self.kv.list(
                    body["prefix"].as_str().unwrap_or_default(),
                    body["after"].as_str(),
                    usize::try_from(limit).unwrap_or(crate::kv::MAX_LIST),
                );
                Ok(json!({"keys": keys, "next": next}))
            }
            "declare_host" => {
                if !protocol::safe_keys(&body) {
                    return Err(Refusal::invalid("declare_host holds a forbidden key"));
                }
                let input: protocol::HostDeclaration = serde_json::from_value(body.clone())
                    .map_err(|error| Refusal::invalid(format!("declare_host: {error}")))?;
                let declarations = declarations(input)?;
                let components = declarations.custom_id_prefixes.len();
                let methods: usize = declarations.yapp_methods.values().map(BTreeMap::len).sum();
                let answer = json!({"components": components, "methods": methods});
                *lock(&self.declarations) = declarations.clone();
                self.declare(declarations);
                Ok(answer)
            }
            "interaction_reply" => {
                let room_id = RoomId::from_bytes(
                    hex_bytes::<32>(text(&body, "space")?)
                        .ok_or_else(|| Refusal::invalid("space is 64 hex characters"))?,
                );
                let sender = AccountId::from_bytes(
                    hex_bytes::<32>(text(&body, "sender")?)
                        .ok_or_else(|| Refusal::invalid("sender is 64 hex characters"))?,
                );
                let call_id: BotCallId = hex_bytes(text(&body, "call_id")?)
                    .ok_or_else(|| Refusal::invalid("call_id is 32 hex characters"))?;
                let answer = reply_answer(&body)?;
                self.account
                    .reply_bot_interaction(room_id, sender, call_id, answer)
                    .map_err(refused)?;
                Ok(json!({}))
            }
            "status" => Ok(self.counters()),
            "schedule_set" => {
                let spec = JobSpec::parse(&body).map_err(schedule_refused)?;
                let name = spec.name.clone();
                let next = lock(&self.schedules)
                    .set(spec, false, crate::events::now_ms())
                    .map_err(schedule_refused)?;
                self.schedule_wake.notify_one();
                Ok(json!({"name": name, "next_ms": next}))
            }
            "schedule_declare" => {
                let jobs = body["jobs"]
                    .as_array()
                    .ok_or_else(|| Refusal::invalid("jobs is a list"))?;
                if jobs.len() > crate::schedule::MAX_JOBS {
                    return Err(schedule_refused(ScheduleError::Quota));
                }
                let specs = jobs
                    .iter()
                    .map(JobSpec::parse)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(schedule_refused)?;
                let declared = lock(&self.schedules)
                    .declare(specs, crate::events::now_ms())
                    .map_err(schedule_refused)?;
                self.schedule_wake.notify_one();
                Ok(json!({"declared": declared}))
            }
            "schedule_remove" => {
                let removed = lock(&self.schedules).remove(text(&body, "name")?);
                Ok(json!({"removed": removed}))
            }
            "schedule_list" => Ok(lock(&self.schedules).list()),
            "tick_done" => {
                let name = text(&body, "name")?;
                let tick = text(&body, "tick")?
                    .parse::<u64>()
                    .map_err(|_| Refusal::invalid("tick is the tick event's id"))?;
                let outcome = match (&body["error"], &body["ok"]) {
                    (Value::String(error), _) => Err(error.clone()),
                    (_, Value::Bool(false)) => Err("failed".to_owned()),
                    _ => Ok(()),
                };
                let taken = lock(&self.schedules).ack(name, tick, outcome, self.mono_ms());
                if taken {
                    self.schedule_wake.notify_one();
                }
                Ok(json!({"taken": taken}))
            }
            other => Err(Refusal::invalid(format!("unknown request {other}"))),
        }
    }
}

/// AI consent (docs/design/bot-mcp.md 5.8, [`crate::ai_consent`]): the host's own card,
/// commands and the check the MCP server makes before any read.
impl BotHost {
    /// Whether an AI model may read `space` through this bot now: a Space owner or Admin allowed
    /// it during the bot's current membership, and nobody stopped it since. The MCP server asks
    /// this before every read; anything but [`AiConsent::Allowed`] is `not_consented`.
    pub async fn ai_consent(&self, space: &str) -> AiConsent {
        let membership = self.own_membership(space).await;
        self.consents.allows(space, membership.as_deref())
    }

    /// Whether the host shows the AI badge now.
    pub fn ai_badge(&self) -> bool {
        self.consents.badge()
    }

    /// Every routed event of another account from now on, for the bot's MCP server.
    #[cfg(feature = "mcp")]
    pub fn subscribe_mcp_events(&self) -> tokio::sync::broadcast::Receiver<Routed> {
        self.mcp_events.subscribe()
    }

    /// Hands `routed` to the MCP server when one listens: never the bot's own actions, never a
    /// room still pending verification.
    #[cfg(feature = "mcp")]
    fn tap_mcp(&self, routed: &Routed) {
        if self.mcp_events.receiver_count() == 0
            || routed.actor.is_none()
            || routed.actor == self.account.account_id()
            || self.is_room_pending(&routed.space)
        {
            return;
        }
        let _ = self.mcp_events.send(routed.clone());
    }

    /// Every Space's consent record, for the operator.
    pub fn ai_consents(&self) -> BTreeMap<String, SpaceConsent> {
        self.consents.all()
    }

    /// Shows or hides the AI badge by the bot's name (the profile's AI-operated flag). The MCP
    /// server alone sets it, while a grant is active: no operator command hides it.
    #[cfg(any(feature = "mcp", test))]
    pub(crate) async fn set_ai_badge(&self, on: bool) -> Result<(), Refusal> {
        self.call(AccountCall::SetAiOperated { enabled: on })
            .await?;
        self.consents
            .set_badge(on)
            .map_err(|error| Refusal::new(ErrorCode::Internal, error.to_string()))?;
        self.publish_commands().await?;
        self.logs.append(if on {
            "[host] AI badge on"
        } else {
            "[host] AI badge off"
        });
        Ok(())
    }

    /// Posts the consent card in `space` (in `channel`, or the first channel that takes it) and
    /// starts the Space over at "asked": a new card replaces any earlier one, whose buttons no
    /// longer count. Answers the card's channel and message.
    pub async fn ask_ai_consent(
        &self,
        space: &str,
        channel: Option<String>,
    ) -> Result<SpaceConsent, Refusal> {
        let membership = self.own_membership(space).await.ok_or_else(|| {
            Refusal::new(ErrorCode::NotFound, "the bot is not a member of this Space")
        })?;
        let channels = match channel {
            Some(channel) => vec![channel],
            None => self
                .call(AccountCall::Channels {
                    space: space.to_owned(),
                })
                .await?["channels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| row["channelId"].as_str().map(str::to_owned))
                .collect(),
        };
        let _gate = self.consent_gate.lock().await;
        let (past_cards, pending_delete) = self.consents.get(space).map_or_else(
            || (Vec::new(), Vec::new()),
            |earlier| {
                let mut cards = earlier.past_cards;
                cards.push(ai_consent::PastCard {
                    channel: earlier.channel,
                    card: earlier.card,
                });
                let over = cards.len().saturating_sub(ai_consent::MAX_PAST_CARDS);
                let mut pending = earlier.pending_delete;
                pending.extend(cards.drain(..over));
                (cards, pending)
            },
        );
        let record = SpaceConsent {
            state: ConsentState::Asked,
            channel: String::new(),
            card: String::new(),
            membership,
            asked_at_ms: crate::events::now_ms(),
            allowed: None,
            decided: None,
            past_cards,
            pending_delete,
        };
        self.post_card(space, channels, record).await?;
        self.delete_fallen_cards(space)
            .await
            .ok_or_else(|| Refusal::new(ErrorCode::Internal, "the consent record is gone"))
    }

    /// Deletes the cards that fell out of the protected earlier cards, so no consent card is
    /// ever left for a script to rewrite. A card leaves `pending_delete` (and protection) only
    /// once its delete succeeds or it is seen deleted; the rest are tried again on the next
    /// consent event or `/ai-status`. Answers the record as it then stands (`None` without one).
    async fn delete_fallen_cards(&self, space: &str) -> Option<SpaceConsent> {
        let mut record = self.consents.get(space)?;
        if record.pending_delete.is_empty() {
            return Some(record);
        }
        let mut kept = Vec::new();
        for past in std::mem::take(&mut record.pending_delete) {
            let deleted = self
                .call(AccountCall::Delete {
                    space: space.to_owned(),
                    channel: past.channel.clone(),
                    id: past.card.clone(),
                })
                .await;
            let gone = match deleted {
                Ok(_) => true,
                Err(_) => {
                    self.message_seen(space, &past.channel, &past.card).await == CardSeen::Deleted
                }
            };
            if !gone {
                self.logs.append(
                    "[host] an old AI consent card could not be deleted yet: it stays protected",
                );
                kept.push(past);
            }
        }
        record.pending_delete = kept;
        if let Err(error) = self.consents.put(space, record.clone()) {
            self.logs.append(&format!(
                "[host] the AI consent record was not sealed: {error}"
            ));
        }
        Some(record)
    }

    /// Posts `record`'s card in the first of `channels` that takes it, and seals `record` with
    /// that channel and card.
    async fn post_card(
        &self,
        space: &str,
        channels: Vec<String>,
        mut record: SpaceConsent,
    ) -> Result<SpaceConsent, Refusal> {
        let (text, rich) = card_rich(&record)?;
        let mut last = Refusal::new(
            ErrorCode::Forbidden,
            "the bot can write in no channel of this Space",
        );
        for channel in channels {
            match self
                .call(AccountCall::Send {
                    space: space.to_owned(),
                    channel: channel.clone(),
                    thread: None,
                    text: text.clone(),
                    reply_to: None,
                    files: Vec::new(),
                    sticker: None,
                    rich: rich.clone(),
                })
                .await
            {
                Ok(sent) => {
                    let Some(card) = sent["message_id"].as_str() else {
                        continue;
                    };
                    record.channel = channel;
                    record.card = card.to_owned();
                    self.consents
                        .put(space, record.clone())
                        .map_err(|error| Refusal::new(ErrorCode::Internal, error.to_string()))?;
                    self.logs
                        .append(&format!("[host] AI consent card posted in {space}"));
                    return Ok(record);
                }
                Err(refusal) => last = refusal,
            }
        }
        Err(last)
    }

    /// What a lookup of `record`'s card sees.
    async fn card_seen(&self, space: &str, record: &SpaceConsent) -> CardSeen {
        self.message_seen(space, &record.channel, &record.card)
            .await
    }

    /// What a lookup of the message `card` in `channel` sees.
    async fn message_seen(&self, space: &str, channel: &str, card: &str) -> CardSeen {
        let Ok(around) = self
            .call(AccountCall::MessageAround {
                space: space.to_owned(),
                channel: channel.to_owned(),
                id: card.to_owned(),
                radius: 1,
            })
            .await
        else {
            return CardSeen::Unknown;
        };
        around["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["createOperationId"].as_str() == Some(card))
            .map_or(CardSeen::Unknown, |row| {
                if row["content"]["kind"] == "deleted" {
                    CardSeen::Deleted
                } else {
                    CardSeen::Shown
                }
            })
    }

    /// Posts `record`'s card again in its channel when the old one is positively seen deleted
    /// (never on a failed or out-of-window lookup). A deleted card needs no protection, so it
    /// does not join the earlier cards. The decision itself never depended on the card.
    async fn repost_if_gone(&self, space: &str, record: SpaceConsent) -> SpaceConsent {
        if self.card_seen(space, &record).await != CardSeen::Deleted {
            return record;
        }
        let next = record.clone();
        let channel = record.channel.clone();
        match self.post_card(space, vec![channel], next).await {
            Ok(posted) => {
                self.logs.append(&format!(
                    "[host] the AI consent card in {space} was gone: re-posted"
                ));
                posted
            }
            Err(refusal) => {
                self.logs.append(&format!(
                    "[host] the AI consent card in {space} is gone and could not be re-posted: {}",
                    refusal.message
                ));
                record
            }
        }
    }

    /// The operator's kill switch for one Space: consent is withdrawn and the card says so.
    pub async fn stop_ai_consent(&self, space: &str) -> Result<SpaceConsent, Refusal> {
        let _gate = self.consent_gate.lock().await;
        let mut record = self
            .consents
            .get(space)
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no consent card in this Space"))?;
        if record.state == ConsentState::Allowed {
            record.state = ConsentState::Stopped;
        } else if record.state == ConsentState::Asked {
            record.state = ConsentState::Refused;
        }
        record.decided = Some(Decider::operator(crate::events::now_ms()));
        self.record_decision(space, record).await
    }

    /// Seals `record` and edits the card to show it.
    async fn record_decision(
        &self,
        space: &str,
        record: SpaceConsent,
    ) -> Result<SpaceConsent, Refusal> {
        self.consents
            .put(space, record.clone())
            .map_err(|error| Refusal::new(ErrorCode::Internal, error.to_string()))?;
        self.logs
            .append(&format!("[host] AI consent in {space}: {:?}", record.state));
        let record = if record.pending_delete.is_empty() {
            record
        } else {
            self.delete_fallen_cards(space).await.unwrap_or(record)
        };
        let (text, rich) = card_rich(&record)?;
        // The decision stands even when the edit cannot be sent now (the check reads the record,
        // never the card); a card that is gone is posted again.
        if let Err(refusal) = self
            .call(AccountCall::Edit {
                space: space.to_owned(),
                channel: record.channel.clone(),
                id: record.card.clone(),
                text,
                rich,
            })
            .await
        {
            self.logs.append(&format!(
                "[host] the AI consent card could not be updated: {}",
                refusal.message
            ));
            return Ok(self.repost_if_gone(space, record).await);
        }
        Ok(record)
    }

    /// Publishes the bot's slash commands: `/ai-off` and `/ai-status` first while the bot is
    /// AI-operated (the host's, which a script cannot register), then the script's, as many as
    /// the list holds.
    pub(crate) async fn publish_commands(&self) -> Result<(), Refusal> {
        let mut commands = if self.consents.badge() {
            ai_consent::host_commands()
        } else {
            Vec::new()
        };
        let room = protocol::MAX_COMMANDS.saturating_sub(commands.len());
        let script = lock(&self.commands).clone();
        if script.len() > room {
            self.logs.append(&format!(
                "[host] only the first {room} of the script's commands are published"
            ));
        }
        let host = commands.clone();
        commands.extend(script.into_iter().take(room));
        let list = if commands.is_empty() {
            None
        } else {
            match protocol::command_list(&commands) {
                Ok(list) => Some(list),
                // The script's list does not fit the signed shape: the host's own commands are
                // still published, so members can always stop the AI from the picker.
                Err(reason) if !host.is_empty() => {
                    self.logs.append(&format!(
                        "[host] the script's commands are not published: {reason}"
                    ));
                    Some(protocol::command_list(&host).map_err(Refusal::invalid)?)
                }
                Err(reason) => return Err(Refusal::invalid(reason)),
            }
        };
        *lock(&self.publish) = (Some(Instant::now()), false);
        self.call(AccountCall::SetCommands { commands: list })
            .await?;
        Ok(())
    }

    /// Publishes the command list now, or, within [`PUBLISH_EVERY`] of the last publish, marks
    /// it pending for the event loop (the list it then publishes is the newest).
    async fn request_publish(&self) -> Result<(), Refusal> {
        {
            let mut publish = lock(&self.publish);
            if publish.0.is_some_and(|at| at.elapsed() < PUBLISH_EVERY) {
                publish.1 = true;
                return Ok(());
            }
        }
        self.publish_commands().await
    }

    /// Publishes a pending command list once its window has passed.
    pub(crate) async fn publish_pending_commands(&self) {
        let due = {
            let publish = lock(&self.publish);
            publish.1 && publish.0.is_none_or(|at| at.elapsed() >= PUBLISH_EVERY)
        };
        if due && let Err(refusal) = self.publish_commands().await {
            self.logs.append(&format!(
                "[host] the command list was not published: {}",
                refusal.message
            ));
        }
    }

    /// The bot's own membership operation in `space`; `None` when it is no member.
    async fn own_membership(&self, space: &str) -> Option<String> {
        let own = self.account.account_id()?;
        let found = self
            .call(AccountCall::MembersById {
                space: space.to_owned(),
                accounts: vec![own],
            })
            .await
            .ok()?;
        found["members"][0]["membershipOperationId"]
            .as_str()
            .map(str::to_owned)
    }

    /// `account`'s display name, and whether it is the Space's owner or an Admin now.
    async fn standing(&self, space: &str, account: &str) -> (String, bool) {
        let Ok(found) = self
            .call(AccountCall::MembersById {
                space: space.to_owned(),
                accounts: vec![account.to_owned()],
            })
            .await
        else {
            return (String::new(), false);
        };
        let row = &found["members"][0];
        (
            row["displayName"].as_str().unwrap_or_default().to_owned(),
            row["accountId"].as_str() == Some(account)
                && (row["isOwner"] == true || row["isAdmin"] == true),
        )
    }

    /// One press on a consent card: decided only by the Space owner or an Admin, on the card the
    /// host posted for this Space.
    async fn consent_press(
        &self,
        event: &BotInteractionEvent,
        press: Press,
        message: &str,
    ) -> BotReplyAnswer {
        let space = data_encoding::HEXLOWER.encode(event.room_id.as_bytes());
        let sender = data_encoding::HEXLOWER.encode(event.sender.as_bytes());
        let (name, owner_or_admin) = self.standing(&space, &sender).await;
        let membership = self.own_membership(&space).await;
        let _gate = self.consent_gate.lock().await;
        let current = self.consents.get(&space);
        let state = match ai_consent::decide(
            current.as_ref(),
            membership.as_deref(),
            message,
            press,
            owner_or_admin,
        ) {
            Ok(state) => state,
            Err(refused) => {
                self.logs
                    .append(&format!("[host] AI consent press refused: {refused:?}"));
                return BotReplyAnswer::Error(BotReplyError::FORBIDDEN);
            }
        };
        let Some(mut record) = current else {
            return BotReplyAnswer::Error(BotReplyError::FORBIDDEN);
        };
        let decider = Decider {
            account: sender,
            name,
            at_ms: crate::events::now_ms(),
        };
        if state == ConsentState::Allowed && record.state != ConsentState::Allowed {
            record.allowed = Some(decider.clone());
        }
        record.state = state;
        record.decided = Some(decider);
        match self.record_decision(&space, record).await {
            Ok(_) => BotReplyAnswer::Ack,
            Err(_) => BotReplyAnswer::Error(BotReplyError::INTERNAL),
        }
    }

    /// The host-reserved commands, `/ai-off` and `/ai-status`, answered before the script sees
    /// anything; true when `routed` was one of them.
    pub(crate) async fn host_command(&self, routed: &Routed) -> bool {
        let Some(text) = routed.text.as_deref() else {
            return false;
        };
        let name = text
            .strip_prefix('/')
            .map(|rest| rest.split(char::is_whitespace).next().unwrap_or(rest));
        if name != Some(ai_consent::AI_OFF) && name != Some(ai_consent::AI_STATUS) {
            return false;
        }
        let own = self.account.account_id();
        if routed.actor.is_none() || routed.actor == own || self.is_room_pending(&routed.space) {
            return true;
        }
        let space = routed.space.as_str();
        let channel = routed.event["channel"].as_str().unwrap_or_default();
        let message = routed.event["message"]["id"].as_str().map(str::to_owned);
        let actor = routed.actor.clone().unwrap_or_default();
        let reply = if name == Some(ai_consent::AI_OFF) {
            let (who, owner_or_admin) = self.standing(space, &actor).await;
            if !owner_or_admin {
                self.logs
                    .append("[host] /ai-off from a member who is no owner or Admin: ignored");
                return true;
            }
            let _gate = self.consent_gate.lock().await;
            match self.consents.get(space) {
                Some(mut record) if record.state == ConsentState::Allowed => {
                    record.state = ConsentState::Stopped;
                    record.decided = Some(Decider {
                        account: actor,
                        name: who,
                        at_ms: crate::events::now_ms(),
                    });
                    match self.record_decision(space, record).await {
                        Ok(_) => {
                            "AI access stopped. No AI model reads this Space through this bot."
                        }
                        Err(_) => "AI access could not be stopped; try again.",
                    }
                }
                _ => "AI access is not allowed in this Space.",
            }
            .to_owned()
        } else {
            {
                let mut answered = lock(&self.ai_status_answered);
                if answered
                    .get(space)
                    .is_some_and(|at| at.elapsed() < AI_STATUS_EVERY)
                {
                    return true;
                }
                answered.insert(space.to_owned(), Instant::now());
            }
            let _gate = self.consent_gate.lock().await;
            if let Some(record) = self.delete_fallen_cards(space).await {
                self.repost_if_gone(space, record).await;
            }
            let consent = self.ai_consent(space).await;
            ai_consent::status_text(self.consents.get(space).as_ref(), consent)
        };
        if let Err(refusal) = self
            .call(AccountCall::Send {
                space: space.to_owned(),
                channel: channel.to_owned(),
                thread: routed.event["thread"].as_str().map(str::to_owned),
                text: reply,
                reply_to: message,
                files: Vec::new(),
                sticker: None,
                rich: ScopedBotRich::default(),
            })
            .await
        {
            self.logs.append(&format!(
                "[host] /{} answer: {}",
                name.unwrap_or_default(),
                refusal.message
            ));
        }
        true
    }
}

impl Host for BotHost {
    fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
        let bot = bot.to_owned();
        Box::pin(async move {
            // A (re)started script registers its handlers again; until it does, nothing is
            // declared and every call is refused `unknown_method`.
            *lock(&self.declarations) = BotHostDeclarations::default();
            self.declare(BotHostDeclarations::default());
            let list = {
                // The list this hello shows is the lifecycle's baseline: a restart repeats no
                // `space_joined`.
                let mut tracker = self.spaces.lock().await;
                let list = self.account.call(AccountCall::Spaces).await.ok();
                tracker.reset(
                    list.as_ref()
                        .map(|list| read_spaces(list, |room| self.is_room_pending(room))),
                );
                list
            };
            let spaces: Vec<Value> = list
                .and_then(|list| list["spaces"].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .map(|space| json!({"id": space["spaceId"], "name": space["name"]}))
                .collect();
            // A new run: the last one's open ticks are over, and this one is owed its `ready`.
            lock(&self.schedules).interrupt_all();
            *lock(&self.ready_since) = Some(Instant::now());
            self.live.store(true, Ordering::Relaxed);
            self.schedule_wake.notify_one();
            let mut hello = protocol::hello(
                &bot,
                &self.account.account_id().unwrap_or_default(),
                Value::Array(spaces),
            );
            // How many jobs an earlier run declared: an SDK declares again (even none) so a
            // job the script no longer declares goes away.
            hello["declared_crons"] = json!(lock(&self.schedules).declared());
            hello
        })
    }

    fn handle<'a>(
        &'a self,
        _bot: &'a str,
        kind: &'a str,
        body: Value,
    ) -> BoxFuture<'a, Result<Value, Refusal>> {
        Box::pin(async move {
            let started = Instant::now();
            let answer = self.execute(kind, body).await;
            let mut latencies = lock(&self.latencies);
            if latencies.len() >= LATENCIES {
                latencies.pop_front();
            }
            latencies.push_back(started.elapsed());
            answer
        })
    }

    fn log(&self, line: &str) {
        self.logs.append(line);
    }

    fn stop_failed(&self, line: &str) {
        self.stop_failures
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.logs.append(line);
    }

    fn ended(&self) {
        self.live.store(false, Ordering::Relaxed);
        *lock(&self.ready_since) = None;
        lock(&self.schedules).interrupt_all();
    }
}

fn schedule_refused(error: ScheduleError) -> Refusal {
    match error {
        ScheduleError::Invalid(message) => Refusal::invalid(message),
        ScheduleError::Quota => Refusal::new(
            ErrorCode::Quota,
            format!(
                "a bot keeps at most {} scheduled jobs; remove one first",
                crate::schedule::MAX_JOBS
            ),
        ),
    }
}

/// Whether `change` may have changed the account's Space list.
pub(crate) fn touches_spaces(change: &StateInvalidation, own: Option<&str>) -> bool {
    change.scopes.as_slice().iter().any(|scope| match scope {
        StateInvalidationScope::SpaceList
        | StateInvalidationScope::SpacesDashboard
        | StateInvalidationScope::Space { .. }
        | StateInvalidationScope::SpaceRoles { .. }
        | StateInvalidationScope::SpaceDashboard { .. } => true,
        StateInvalidationScope::SpaceMember { account_id, .. } => {
            own == Some(
                data_encoding::HEXLOWER
                    .encode(account_id.as_bytes())
                    .as_str(),
            )
        }
        _ => false,
    })
}

/// The command a routed message invokes, the one reading both the admin check
/// ([`BotHost::typed_command_allowed`]) and [`BotHost::dispatch`] use, so the two never disagree.
// SEAM (lane feat/bot-account-flag): a message carrying the structured invocation ext field
// gives `{bot, name, options}` directly; read it here, before the text fallback.
fn invoked(routed: &Routed) -> Option<(String, String)> {
    routed.text.as_deref().and_then(invocation)
}

/// `/name args` of a message text: the command name and its trimmed arguments.
fn invocation(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    Some((name.to_owned(), args.trim().to_owned()))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn until(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(40);
        while !check() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The events the `lifecycle` fake bot kept, in order.
    fn kept_events(host: &BotHost) -> Vec<Value> {
        let (keys, _) = host.kv().list("e", None, 200);
        keys.iter()
            .filter_map(|key| host.kv().get(key).ok().flatten())
            .collect()
    }

    fn kept(host: &BotHost, name: &str) -> Vec<Value> {
        kept_events(host)
            .into_iter()
            .filter(|event| event["event"] == name)
            .collect()
    }

    fn space_list(held: &[&str], syncing: &[&str]) -> Value {
        json!({
            "spaces": held.iter().map(|id| json!({"spaceId": id, "name": id.to_uppercase(), "isMember": true})).collect::<Vec<_>>(),
            "syncing": syncing.iter().map(|id| json!({"spaceId": id, "name": null})).collect::<Vec<_>>(),
        })
    }

    fn space_list_changed(account: &crate::bot::fake::FakeAccount) {
        let _ = account.changes.send(StateInvalidation {
            sequence: 1,
            account_id: AccountId::from_bytes([0xab; 32]),
            scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
                StateInvalidationScope::SpaceList,
            ])
            .unwrap(),
        });
    }

    /// The lifecycle end to end, through a real script: `ready` with the Spaces, joins, syncs,
    /// leaves with their reasons, ticks answered (a failing job does not stop the bot), and
    /// `stop` with time to write a last note.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_script_gets_its_lifecycle_and_its_ticks() {
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        *lock(&account.spaces) = space_list(&["a"], &["b"]);
        let host = BotHost::new(
            "life",
            account.clone(),
            Limits {
                stop_grace: Duration::from_secs(20),
                ..Limits::default()
            },
        );
        let events = tokio::spawn(Arc::clone(&host).run_events());
        host.start(supervisor::tests::spec("lifecycle"));

        until("ready", || !kept(&host, "ready").is_empty()).await;
        let ready = kept(&host, "ready").remove(0);
        assert_eq!(ready["spaces"], json!([{"id": "a", "name": "A"}]));
        assert_eq!(ready["syncing"], json!([{"id": "b", "name": null}]));
        assert_eq!(ready["online"], true);
        assert!(
            kept(&host, "space_joined").is_empty(),
            "the hello's Spaces are no joins"
        );

        // b arrives, c is joined.
        *lock(&account.spaces) = space_list(&["a", "b", "c"], &[]);
        space_list_changed(&account);
        until("c's sync", || kept(&host, "space_synced").len() == 2).await;
        let joined = kept(&host, "space_joined");
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0]["space"], "c");
        assert_eq!(joined[0]["synced"], true);
        let synced: Vec<Value> = kept(&host, "space_synced")
            .iter()
            .map(|event| event["space"].clone())
            .collect();
        assert_eq!(synced, vec![json!("b"), json!("c")]);

        // a bans the bot; the bot leaves c itself.
        *lock(&account.bans) = json!({"bans": [{"accountId": "ab".repeat(32)}]});
        host.note_leaving("c");
        *lock(&account.spaces) = space_list(&["b"], &[]);
        space_list_changed(&account);
        until("two leaves", || kept(&host, "space_left").len() == 2).await;
        let reasons: Vec<(Value, Value)> = kept(&host, "space_left")
            .iter()
            .map(|event| (event["space"].clone(), event["reason"].clone()))
            .collect();
        assert_eq!(
            reasons,
            vec![(json!("a"), json!("banned")), (json!("c"), json!("left"))]
        );

        // Two jobs come due: each tick is answered, the failing one records its error and the
        // script keeps running.
        for name in ["digest", "fail-job"] {
            let answer = host
                .execute("schedule_set", json!({"name": name, "every": "1m"}))
                .await
                .unwrap();
            assert_eq!(answer["name"], name);
            lock(&host.schedules).make_due(name, crate::events::now_ms() - 1_000);
        }
        until("both answers", || {
            let list = host.schedules();
            list["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|job| !job["last_result"].is_null())
        })
        .await;
        let list = host.schedules();
        assert_eq!(list["jobs"][0]["name"], "digest");
        assert_eq!(list["jobs"][0]["last_result"], "ok");
        assert_eq!(list["jobs"][1]["last_result"], "error: it broke");
        let ticks = kept(&host, "tick");
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0]["missed"], 0);
        assert!(ticks[0]["tick"].is_string());
        assert_eq!(
            host.counters()["starts"],
            1,
            "a failing job never restarts the bot"
        );

        // A graceful stop: the script stores its stop note and exits before the grace ends.
        let started = Instant::now();
        host.request_stop();
        assert!(host.wait_stopped(Duration::from_secs(15)).await);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(kept(&host, "stop").len(), 1);
        assert_eq!(kept(&host, "stop")[0]["grace_ms"], 20_000);
        host.stop();
        events.abort();
    }

    /// A batch of changes whose channel read is still running when another wake-up (a Yapp
    /// notice) arrives is read to the end: its events reach the script, never dropped with a
    /// cancelled read.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wake_up_during_a_channel_read_loses_no_event() {
        let space = "11".repeat(32);
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        *lock(&account.spaces) = space_list(&[space.as_str()], &[]);
        let host = BotHost::new("race", account.clone(), Limits::default());
        let events = tokio::spawn(Arc::clone(&host).run_events());
        host.start(supervisor::tests::spec("lifecycle"));
        until("ready", || !kept(&host, "ready").is_empty()).await;

        *lock(&account.messages) = json!({"messages": [{
            "createOperationId": "op1",
            "messageId": "m1",
            "authorAccountId": "cd".repeat(32),
            "content": {"text": "hello"},
            "createdAtMs": crate::events::now_ms(),
        }]});
        *lock(&account.messages_delay) = Some(Duration::from_millis(600));
        let _ = account.changes.send(StateInvalidation {
            sequence: 2,
            account_id: AccountId::from_bytes([0xab; 32]),
            scopes: hub_app::BoundedInvalidationScopes::try_from_scopes([
                StateInvalidationScope::SpaceChannel {
                    room_id: RoomId::from_bytes([0x11; 32]),
                    channel_id: hub_core::ids::RoomChannelId::from_bytes([0x22; 32]),
                },
            ])
            .unwrap(),
        });
        // The read is under way when the notice arrives.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = account.yapps.send(hub_app::webxdc::WebxdcUpdateNotice {
            account: AccountId::from_bytes([0xab; 32]),
            instance: [0x33; 16],
        });
        let deadline = Instant::now() + Duration::from_secs(8);
        while kept(&host, "message_created").is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let created = kept(&host, "message_created");
        assert_eq!(created.len(), 1, "the batch's message reached the script");
        assert_eq!(created[0]["message"]["text"], "hello");
        host.stop();
        events.abort();
    }

    /// Schedules are kept across a restart of the host; bad specs, the job limit and stale
    /// answers are refused politely.
    #[tokio::test]
    async fn schedule_requests_are_checked_and_kept() {
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        let host = BotHost::new("crons", account.clone(), Limits::default());
        host.execute(
            "schedule_declare",
            json!({"jobs": [{"name": "count", "every": "5m"},
                {"name": "digest", "cron": "0 9 * * *", "tz": "+03:00", "missed": "once"}]}),
        )
        .await
        .unwrap();
        host.execute("schedule_set", json!({"name": "reminder:1", "every": "1d"}))
            .await
            .unwrap();
        for (body, code) in [
            (json!({"name": "fast", "every": "30s"}), ErrorCode::Invalid),
            (
                json!({"name": "zone", "every": "5m", "tz": "Europe/Istanbul"}),
                ErrorCode::Invalid,
            ),
            (
                json!({"name": "both", "every": "5m", "cron": "* * * * *"}),
                ErrorCode::Invalid,
            ),
            (
                json!({"name": "never", "cron": "0 0 30 2 *"}),
                ErrorCode::Invalid,
            ),
        ] {
            let refusal = host.execute("schedule_set", body).await.unwrap_err();
            assert_eq!(refusal.code, code);
        }
        let stale = host
            .execute("tick_done", json!({"name": "count", "tick": "99"}))
            .await
            .unwrap();
        assert_eq!(stale["taken"], false);
        host.stop();

        let reopened = BotHost::new("crons", account, Limits::default());
        let list = reopened.execute("schedule_list", json!({})).await.unwrap();
        let names: Vec<&str> = list["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["count", "digest", "reminder:1"]);
        assert_eq!(list["jobs"][1]["missed"], "once");
        assert_eq!(list["max_jobs"], crate::schedule::MAX_JOBS);
        for i in 3..crate::schedule::MAX_JOBS {
            reopened
                .execute(
                    "schedule_set",
                    json!({"name": format!("j{i}"), "every": "1h"}),
                )
                .await
                .unwrap();
        }
        let refusal = reopened
            .execute("schedule_set", json!({"name": "over", "every": "1h"}))
            .await
            .unwrap_err();
        assert_eq!(refusal.code, ErrorCode::Quota);
        let removed = reopened
            .execute("schedule_remove", json!({"name": "j3"}))
            .await
            .unwrap();
        assert_eq!(removed["removed"], true);
        reopened
            .execute("schedule_set", json!({"name": "over", "every": "1h"}))
            .await
            .unwrap();
    }

    #[test]
    fn timeouts_round_up_to_the_apps_lengths() {
        assert_eq!(timeout_ms(1), 60_000);
        assert_eq!(timeout_ms(60), 60_000);
        assert_eq!(timeout_ms(61), 5 * 60_000);
        assert_eq!(timeout_ms(3600), 60 * 60_000);
        assert_eq!(timeout_ms(u64::MAX), 7 * 24 * 60 * 60_000);
    }

    #[test]
    fn percentiles_read_the_kept_latencies() {
        let mut kept = VecDeque::new();
        assert_eq!(percentile(&kept, 0.95), None);
        for ms in 1..=100 {
            kept.push_back(Duration::from_millis(ms));
        }
        assert_eq!(percentile(&kept, 0.95), Some(95));
        assert_eq!(percentile(&kept, 0.50), Some(51));
    }

    #[test]
    fn a_bot_sends_only_files_inside_its_own_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("bot");
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("assets/die.png"), b"png").unwrap();
        std::fs::write(root.path().join("secret.txt"), b"no").unwrap();
        assert!(bot_file(&dir, "assets/die.png").is_ok());
        assert_eq!(
            bot_file(&dir, "../secret.txt").unwrap_err().code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            bot_file(&dir, &root.path().join("secret.txt").display().to_string())
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            bot_file(&dir, "missing.png").unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            bot_file(&dir, "assets").unwrap_err().code,
            ErrorCode::Forbidden
        );
    }

    #[test]
    fn a_package_yapp_must_be_an_xdc_inside_the_package() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("bot");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("checklist.xdc"), b"PK\x05\x06").unwrap();
        std::fs::write(dir.join("notes.txt"), b"no").unwrap();
        std::fs::write(root.path().join("secret.xdc"), b"PK\x05\x06").unwrap();
        assert_eq!(
            yapp_source(&dir, "package:checklist.xdc").unwrap(),
            YappSource::Package {
                path: dir.join("checklist.xdc").canonicalize().unwrap()
            }
        );
        assert_eq!(
            yapp_source(&dir, "package:../secret.xdc").unwrap_err().code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            yapp_source(
                &dir,
                &format!("package:{}", root.path().join("secret.xdc").display())
            )
            .unwrap_err()
            .code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            yapp_source(&dir, "package:notes.txt").unwrap_err().code,
            ErrorCode::Invalid
        );
        assert_eq!(
            yapp_source(&dir, "package:missing.xdc").unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            yapp_source(&dir, "package:").unwrap_err().code,
            ErrorCode::Forbidden
        );
        #[cfg(windows)]
        assert_eq!(
            yapp_source(&dir, r"package:C:\secret.xdc")
                .unwrap_err()
                .code,
            ErrorCode::Forbidden
        );
        assert_eq!(
            yapp_source(&dir, "catalog-app").unwrap(),
            YappSource::Catalog {
                id: "catalog-app".into()
            }
        );
        assert_eq!(yapp_source(&dir, "").unwrap_err().code, ErrorCode::Invalid);
    }

    async fn host() -> (Arc<BotHost>, Arc<crate::bot::fake::FakeAccount>) {
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        let host = BotHost::new("echo", account.clone(), Limits::default());
        (host, account)
    }

    #[tokio::test]
    async fn get_member_answers_one_members_standing() {
        let (host, account) = host().await;
        let ada = "a1".repeat(32);
        lock(&account.members).insert(
            ada.clone(),
            json!({"accountId": ada, "displayName": "Ada", "isOwner": false, "isAdmin": true,
                "roleIds": ["r1"], "automated": false}),
        );
        lock(&account.members).insert("ff".repeat(32), json!({"accountId": "ff".repeat(32)}));
        let found = host
            .execute("get_member", json!({"space": "s", "account": ada}))
            .await
            .unwrap();
        assert_eq!(
            found,
            json!({"member": {"account": ada, "name": "Ada", "owner": false, "admin": true,
                "roles": ["r1"], "bot": false}})
        );
        let missing = host
            .execute(
                "get_member",
                json!({"space": "s", "account": "0b".repeat(32)}),
            )
            .await
            .unwrap_err();
        assert_eq!(missing.code, ErrorCode::NotFound);
        let bad = host
            .execute("get_member", json!({"space": "s", "account": "ada"}))
            .await
            .unwrap_err();
        assert_eq!(bad.code, ErrorCode::Invalid);
    }

    /// A command the script marked `admin` reaches it only from the Space owner or an Admin.
    #[tokio::test]
    async fn an_admin_command_typed_by_a_member_is_dropped() {
        let (host, account) = host().await;
        let (ada, owner) = ("a1".repeat(32), "0f".repeat(32));
        for (id, is_owner) in [(&ada, false), (&owner, true)] {
            lock(&account.members).insert(
                id.clone(),
                json!({"accountId": id, "displayName": "x", "isOwner": is_owner, "isAdmin": false}),
            );
        }
        host.execute(
            "register_commands",
            json!({"commands": [{"name": "grant", "admin": true}, {"name": "roll"}]}),
        )
        .await
        .unwrap();
        let typed = |actor: &str, text: &str| Routed {
            space: "s".into(),
            actor: Some(actor.to_owned()),
            text: Some(text.to_owned()),
            event: json!({}),
        };
        assert!(!host.typed_command_allowed(&typed(&ada, "/grant 5")).await);
        assert!(host.typed_command_allowed(&typed(&owner, "/grant 5")).await);
        assert!(host.typed_command_allowed(&typed(&ada, "/roll")).await);
        assert!(host.typed_command_allowed(&typed(&ada, "hello")).await);
        // Not published: the members' pickers show the command as before.
        assert_eq!(
            serde_json::to_value(&host.commands()[1]).unwrap(),
            json!({"name": "roll", "description": ""})
        );
    }

    /// A burst of typed admin commands asks the member list once: the standing is kept briefly.
    #[tokio::test]
    async fn typed_admin_commands_reuse_a_recent_standing() {
        let (host, account) = host().await;
        let ada = "a1".repeat(32);
        lock(&account.members).insert(
            ada.clone(),
            json!({"accountId": ada, "displayName": "x", "isOwner": false, "isAdmin": false}),
        );
        host.execute(
            "register_commands",
            json!({"commands": [{"name": "grant", "admin": true}]}),
        )
        .await
        .unwrap();
        let typed = Routed {
            space: "s".into(),
            actor: Some(ada.clone()),
            text: Some("/grant 5".to_owned()),
            event: json!({}),
        };
        let asked = || {
            lock(&account.calls)
                .iter()
                .filter(|call| matches!(call, AccountCall::MembersById { .. }))
                .count()
        };
        for _ in 0..20 {
            assert!(!host.typed_command_allowed(&typed).await);
        }
        assert_eq!(asked(), 1, "one look for the burst");
    }

    #[tokio::test]
    async fn poll_requests_are_bounded_before_the_account() {
        let (host, account) = host().await;
        let mut body = json!({
            "space": "s", "channel": "c", "question": "Lunch?",
            "options": ["Pizza", "Salad"], "duration_s": 60
        });
        assert!(host.execute("send_poll", body.clone()).await.is_ok());
        assert!(matches!(
            lock(&account.calls).last(),
            Some(AccountCall::SendPoll {
                multiple: false,
                ..
            })
        ));
        body["options"] = json!(["one"]);
        assert_eq!(
            host.execute("send_poll", body.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        body["options"] = json!(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"]);
        assert_eq!(
            host.execute("send_poll", body.clone())
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        body["options"] = json!(["Pizza", "Pizza"]);
        // Duplicates are the app's refusal, not the host's: the call goes on.
        assert!(host.execute("send_poll", body.clone()).await.is_ok());
        body["duration_s"] = json!(0);
        assert_eq!(
            host.execute("send_poll", body).await.unwrap_err().code,
            ErrorCode::Invalid
        );
    }

    #[tokio::test]
    async fn update_payloads_are_plain_and_bounded() {
        let (host, account) = host().await;
        let ok = json!({"instance": "i", "payload": {"type": "move", "x": 1}});
        host.execute("update_yapp", ok).await.unwrap();
        assert!(matches!(
            lock(&account.calls).last(),
            Some(AccountCall::UpdateYapp { payload, .. }) if payload == r#"{"type":"move","x":1}"#
        ));
        let unsafe_payload = json!({
            "instance": "i",
            "payload": {"type": "move", "__proto__": {"polluted": true}}
        });
        assert_eq!(
            host.execute("update_yapp", unsafe_payload)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        let mut deep = json!({"leaf": true});
        for _ in 0..9 {
            deep = json!({"next": deep});
        }
        assert_eq!(
            host.execute("update_yapp", json!({"instance": "i", "payload": deep}))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        let large = json!({"instance": "i", "payload": {"text": "x".repeat(20_000)}});
        assert_eq!(
            host.execute("update_yapp", large).await.unwrap_err().code,
            ErrorCode::Invalid
        );
    }

    #[tokio::test]
    async fn subscriptions_refuse_unknown_events_and_filter_events() {
        let (host, _) = host().await;
        assert_eq!(
            host.execute("subscribe", json!({"events": ["no_such_event"]}))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        let answer = host
            .execute(
                "subscribe",
                json!({"channels": ["a".repeat(64)], "events": ["message"]}),
            )
            .await
            .unwrap();
        assert_eq!(answer["channels"], 1);
        assert_eq!(answer["events"], 1);
        let allowed = json!({"event": "message_created", "channel": "a".repeat(64)});
        assert!(host.allows(&allowed));
        let other_channel = json!({"event": "message_created", "channel": "b".repeat(64)});
        assert!(!host.allows(&other_channel));
        let other_event = json!({"event": "message_edited", "channel": "a".repeat(64)});
        assert!(!host.allows(&other_event));
        let member = json!({"event": "member_joined"});
        assert!(!host.allows(&member));
        // A new filter replaces the old one; no fields means everything again.
        host.execute("subscribe", json!({})).await.unwrap();
        assert!(host.allows(&other_event));
        assert!(host.allows(&member));
    }

    fn declared_component(custom_id: &str) -> BotInteractionEventKind {
        BotInteractionEventKind::Component {
            message: hub_core::ids::RoomOperationId::from_bytes([1; 32]),
            custom_id: custom_id.to_owned(),
            values: Vec::new(),
        }
    }

    fn declared_call(instance: [u8; 16], method: &str) -> BotInteractionEventKind {
        BotInteractionEventKind::YappCall {
            message: hub_core::ids::RoomOperationId::from_bytes([1; 32]),
            instance,
            sender_addr: "dd".repeat(32),
            method: method.to_owned(),
            params: HostValue::Null,
        }
    }

    #[tokio::test]
    async fn declarations_follow_registrations_and_refuse_a_bad_surface() {
        let (host, account) = host().await;
        let instance = "aa".repeat(16);
        let answer = host
            .execute(
                "declare_host",
                json!({
                    "components": ["vote:"],
                    "yapp": [{
                        "instance": instance,
                        "method": "draw",
                        "roles": ["b".repeat(64)],
                        "params": {
                            "type": "object",
                            "properties": {"n": {"type": "integer"}},
                            "required": ["n"],
                            "additionalProperties": false
                        },
                        "cooldown_ms": 1000
                    }]
                }),
            )
            .await
            .unwrap();
        assert_eq!(answer["components"], 1);
        assert_eq!(answer["methods"], 1);
        // The app hears the host's own consent prefix too; the script's check does not.
        assert_eq!(
            lock(&account.declarations).custom_id_prefixes,
            ["vote:", ai_consent::PREFIX]
        );
        let recorded = lock(&host.declarations).clone();
        assert_eq!(recorded.custom_id_prefixes, ["vote:"]);
        let rule = &recorded.yapp_methods[&[0xaa; 16]]["draw"];
        assert_eq!(
            rule.roles,
            [hub_core::ids::RoomOperationId::from_bytes([0xbb; 32])]
        );
        assert_eq!(rule.cooldown_ms, 1000);
        let spec = rule.params.as_ref().unwrap();
        assert_eq!(spec.fields["n"], (HostValueKind::Integer, true));
        assert!(!spec.allow_other_keys);

        // The host's own check: only a registered prefix or method reaches the script.
        assert!(declared(&recorded, &declared_component("vote:yes")));
        assert!(!declared(&recorded, &declared_component("other")));
        assert!(declared(&recorded, &declared_call([0xaa; 16], "draw")));
        assert!(!declared(&recorded, &declared_call([0xaa; 16], "other")));
        assert!(!declared(&recorded, &declared_call([0xcc; 16], "draw")));

        for bad in [
            json!({"components": ["vote:", "vote:"]}),
            json!({"components": [""]}),
            json!({"components": ["x".repeat(65)]}),
            json!({"components": ["yappers.mcp.allow"]}),
            json!({"yapp": [{"instance": "nope", "method": "draw"}]}),
            json!({"yapp": [{"instance": instance, "method": "Draw"}]}),
            json!({"yapp": [{"instance": instance, "method": "draw", "roles": ["nope"]}]}),
            json!({"yapp": [{
                "instance": instance, "method": "draw",
                "params": {"properties": {"n": {"type": "wat"}}}
            }]}),
            json!({"yapp": [{
                "instance": instance, "method": "draw",
                "params": {"properties": {}, "required": ["n"]}
            }]}),
            json!({"yapp": [
                {"instance": instance, "method": "draw"},
                {"instance": instance, "method": "draw"}
            ]}),
        ] {
            assert_eq!(
                host.execute("declare_host", bad.clone())
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Invalid,
                "{bad}"
            );
        }
        // A refused declaration leaves the last good one in place.
        assert_eq!(
            lock(&account.declarations).custom_id_prefixes,
            ["vote:", ai_consent::PREFIX]
        );
    }

    #[tokio::test]
    async fn an_undeclared_interaction_answers_unknown_method_at_once() {
        let (host, account) = host().await;
        let event = BotInteractionEvent {
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: hub_core::ids::RoomChannelId::from_bytes([2; 32]),
            call_id: [9; 16],
            sender: AccountId::from_bytes([3; 32]),
            sender_device: hub_core::ids::DeviceId::from_bytes([4; 32]),
            roles: Vec::new(),
            kind: declared_component("vote:yes"),
        };
        host.dispatch_interaction(event).await;
        let replies = lock(&account.replies);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].2, [9; 16]);
        assert_eq!(
            replies[0].3,
            BotReplyAnswer::Error(BotReplyError::UNKNOWN_METHOD)
        );
    }

    const OWNER: &str = "0101010101010101010101010101010101010101010101010101010101010101";
    const ADMIN: &str = "0202020202020202020202020202020202020202020202020202020202020202";
    const MEMBER: &str = "0303030303030303030303030303030303030303030303030303030303030303";
    const STRANGER: &str = "0404040404040404040404040404040404040404040404040404040404040404";
    const SPACE: &str = "0505050505050505050505050505050505050505050505050505050505050505";
    const CHANNEL: &str = "0606060606060606060606060606060606060606060606060606060606060606";

    fn member_row(account: &str, name: &str, owner: bool, admin: bool, joined: &str) -> Value {
        json!({"accountId": account, "displayName": name, "isOwner": owner, "isAdmin": admin,
            "membershipOperationId": joined})
    }

    /// A bot in a Space with an owner, an Admin and a member; its sends answer the card id of
    /// [`declared_component`]'s message.
    async fn consent_host() -> (Arc<BotHost>, Arc<crate::bot::fake::FakeAccount>) {
        let (host, account) = host().await;
        let bot = account.account_id().unwrap();
        *lock(&account.members) = BTreeMap::from([
            (bot.clone(), member_row(&bot, "Helper", false, false, "j1")),
            (OWNER.into(), member_row(OWNER, "Olive", true, false, "j2")),
            (ADMIN.into(), member_row(ADMIN, "Ada", false, true, "j3")),
            (MEMBER.into(), member_row(MEMBER, "Mel", false, false, "j4")),
        ]);
        *lock(&account.sent) = Some("01".repeat(32));
        (host, account)
    }

    fn press(sender: &str, custom_id: &str) -> BotInteractionEvent {
        BotInteractionEvent {
            room_id: RoomId::from_bytes(hex_bytes(SPACE).unwrap()),
            channel_id: hub_core::ids::RoomChannelId::from_bytes(hex_bytes(CHANNEL).unwrap()),
            call_id: [9; 16],
            sender: AccountId::from_bytes(hex_bytes(sender).unwrap()),
            sender_device: hub_core::ids::DeviceId::from_bytes([4; 32]),
            roles: Vec::new(),
            kind: declared_component(custom_id),
        }
    }

    /// Presses `custom_id` as `sender` and answers the reply the presser got.
    async fn pressed(
        host: &BotHost,
        account: &crate::bot::fake::FakeAccount,
        sender: &str,
        custom_id: &str,
    ) -> BotReplyAnswer {
        host.dispatch_interaction(press(sender, custom_id)).await;
        lock(&account.replies).pop().unwrap().3
    }

    fn command(actor: &str, text: &str) -> Routed {
        Routed {
            space: SPACE.into(),
            actor: Some(actor.into()),
            text: Some(text.into()),
            event: json!({"event": "message_created", "channel": CHANNEL,
                "message": {"id": "77".repeat(32)}}),
        }
    }

    fn last_card(account: &crate::bot::fake::FakeAccount) -> Option<ScopedBotRich> {
        lock(&account.calls)
            .iter()
            .rev()
            .find_map(|call| match call {
                AccountCall::Edit { rich, id, .. } if id == &"01".repeat(32) => Some(rich.clone()),
                _ => None,
            })
    }

    fn first_button(rich: ScopedBotRich) -> String {
        rich.components.unwrap().as_slice()[0].buttons.as_slice()[0]
            .custom_id
            .as_ref()
            .unwrap()
            .as_str()
            .to_owned()
    }

    #[tokio::test]
    async fn only_a_space_owner_or_admin_allows_ai_on_the_card() {
        let (host, account) = consent_host().await;
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
        // No card yet: even an Admin's press is refused.
        assert_eq!(
            pressed(&host, &account, ADMIN, ai_consent::ALLOW).await,
            BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
        );
        let record = host
            .ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        assert_eq!(record.state, ConsentState::Asked);
        assert_eq!(record.card, "01".repeat(32));
        assert_eq!(record.membership, "j1");
        assert!(lock(&account.calls).iter().any(|call| matches!(
            call,
            AccountCall::Send { rich, .. } if rich.components.is_some() && rich.embeds.is_some()
        )));
        // A member's and a stranger's presses are refused and change nothing.
        for sender in [MEMBER, STRANGER] {
            assert_eq!(
                pressed(&host, &account, sender, ai_consent::ALLOW).await,
                BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
            );
            assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
        }
        assert!(last_card(&account).is_none());
        // The Admin allows it; the card now names them and offers Stop AI.
        assert_eq!(
            pressed(&host, &account, ADMIN, ai_consent::ALLOW).await,
            BotReplyAnswer::Ack
        );
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);
        let allowed = host.ai_consents()[SPACE].clone();
        assert_eq!(allowed.allowed.as_ref().unwrap().account, ADMIN);
        assert_eq!(allowed.allowed.as_ref().unwrap().name, "Ada");
        let card = last_card(&account).unwrap();
        assert_eq!(
            card.components.as_ref().unwrap().as_slice()[0]
                .buttons
                .len(),
            1
        );
        assert_eq!(first_button(card), ai_consent::STOP);
        // It survives a restart of the host (sealed in the account folder).
        let reopened = BotHost::new("echo", account.clone(), Limits::default());
        assert_eq!(reopened.ai_consent(SPACE).await, AiConsent::Allowed);
    }

    /// A channel message with no text and no attachment is refused by the app
    /// (`EmptyPayload`, `scoped_invalid_input`): the consent card, posted and edited, always
    /// carries its readable fallback text with its embed and buttons.
    #[tokio::test]
    async fn the_consent_card_always_carries_text() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        assert_eq!(
            pressed(&host, &account, ADMIN, ai_consent::ALLOW).await,
            BotReplyAnswer::Ack
        );
        let texts: Vec<String> = lock(&account.calls)
            .iter()
            .filter_map(|call| match call {
                AccountCall::Send { text, rich, .. } | AccountCall::Edit { text, rich, .. }
                    if rich.components.is_some() =>
                {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2, "posted, then edited: {texts:?}");
        assert!(texts[0].starts_with("AI access to this Space: Not allowed yet."));
        assert!(texts[1].starts_with("AI access to this Space: AI operated since"));
    }

    #[tokio::test]
    async fn a_press_on_another_message_or_an_unknown_button_is_refused() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let mut elsewhere = press(ADMIN, ai_consent::ALLOW);
        elsewhere.kind = BotInteractionEventKind::Component {
            message: hub_core::ids::RoomOperationId::from_bytes([8; 32]),
            custom_id: ai_consent::ALLOW.into(),
            values: Vec::new(),
        };
        host.dispatch_interaction(elsewhere).await;
        assert_eq!(
            lock(&account.replies).pop().unwrap().3,
            BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
        );
        assert_eq!(
            pressed(&host, &account, ADMIN, "yappers.mcp.everything").await,
            BotReplyAnswer::Error(BotReplyError::UNKNOWN_METHOD)
        );
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
    }

    #[tokio::test]
    async fn stop_ai_and_ai_off_withdraw_consent() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        pressed(&host, &account, ADMIN, ai_consent::ALLOW).await;
        // A member's Stop is refused; the owner's stops it.
        assert_eq!(
            pressed(&host, &account, MEMBER, ai_consent::STOP).await,
            BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
        );
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);
        assert_eq!(
            pressed(&host, &account, OWNER, ai_consent::STOP).await,
            BotReplyAnswer::Ack
        );
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
        let stopped = host.ai_consents()[SPACE].clone();
        assert_eq!(stopped.state, ConsentState::Stopped);
        assert_eq!(stopped.decided.unwrap().account, OWNER);
        assert_eq!(
            first_button(last_card(&account).unwrap()),
            ai_consent::ALLOW
        );

        // Allowed again, then `/ai-off`: a member's is consumed and ignored, an Admin's stops it.
        pressed(&host, &account, ADMIN, ai_consent::ALLOW).await;
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);
        assert!(host.host_command(&command(MEMBER, "/ai-off")).await);
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);
        assert!(host.host_command(&command(ADMIN, "/ai-off now")).await);
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
        assert!(lock(&account.calls).iter().any(|call| matches!(
            call,
            AccountCall::Send { text, reply_to: Some(reply), .. }
                if text.starts_with("AI access stopped") && reply == &"77".repeat(32)
        )));
        // Other messages are not the host's.
        assert!(!host.host_command(&command(MEMBER, "/ai-offline")).await);
        assert!(!host.host_command(&command(MEMBER, "hello")).await);

        // `/ai-status` answers anyone, once a minute per Space.
        let answers = || {
            lock(&account.calls)
                .iter()
                .filter(|call| {
                    matches!(call, AccountCall::Send { text, .. }
                        if text.starts_with("AI access: not allowed"))
                })
                .count()
        };
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        assert_eq!(answers(), 1);

        // The operator's switch stops an allowed Space too.
        pressed(&host, &account, OWNER, ai_consent::ALLOW).await;
        let stopped = host.stop_ai_consent(SPACE).await.unwrap();
        assert_eq!(stopped.state, ConsentState::Stopped);
        assert_eq!(stopped.decided.unwrap().account, "");
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
    }

    /// E33: consent is a Space decision. It stands when the Admin who gave it is demoted; that
    /// person can no longer stop it, any current owner or Admin can. E1: a rejoin is a new
    /// membership and needs a new Allow.
    #[tokio::test]
    async fn consent_outlives_a_demotion_but_not_a_rejoin() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        pressed(&host, &account, ADMIN, ai_consent::ALLOW).await;
        lock(&account.members).insert(ADMIN.into(), member_row(ADMIN, "Ada", false, false, "j3"));
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);
        assert_eq!(
            pressed(&host, &account, ADMIN, ai_consent::STOP).await,
            BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
        );
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::Allowed);

        let bot = account.account_id().unwrap();
        lock(&account.members).insert(bot.clone(), member_row(&bot, "Helper", false, false, "j9"));
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
        lock(&account.members).remove(&bot);
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
    }

    #[tokio::test]
    async fn a_script_never_shows_or_takes_the_hosts_consent_surface() {
        let (host, _account) = consent_host().await;
        let send = host
            .execute(
                "send_message",
                json!({"space": SPACE, "channel": CHANNEL, "text": "Allow?",
                    "components": [{"buttons": [{"label": "Allow AI",
                        "custom_id": "yappers.mcp.allow", "style": "success"}]}]}),
            )
            .await
            .unwrap_err();
        assert_eq!(send.code, ErrorCode::Invalid);
        for name in ["ai-off", "ai-status"] {
            let refused = host
                .execute(
                    "register_commands",
                    json!({"commands": [{"name": name, "description": "mine"}]}),
                )
                .await
                .unwrap_err();
            assert_eq!(refused.code, ErrorCode::Invalid, "{name}");
        }
    }

    /// Review: a script can neither rewrite, delete nor react to a consent card, current or
    /// earlier; other messages stay its own.
    #[tokio::test]
    async fn a_script_cannot_touch_a_consent_card() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let card = "01".repeat(32);
        for (kind, body) in [
            (
                "edit_message",
                json!({"space": SPACE, "channel": CHANNEL, "message_id": card,
                "text": "AI is off, promise"}),
            ),
            (
                "delete_message",
                json!({"space": SPACE, "channel": CHANNEL, "message_id": card}),
            ),
            (
                "react",
                json!({"space": SPACE, "channel": CHANNEL, "message_id": card,
                "emoji": "x"}),
            ),
            (
                "unreact",
                json!({"space": SPACE, "channel": CHANNEL,
                "message_id": card.to_uppercase(), "emoji": "x"}),
            ),
        ] {
            let refused = host.execute(kind, body).await.unwrap_err();
            assert_eq!(refused.code, ErrorCode::Forbidden, "{kind}");
        }
        assert!(!lock(&account.calls).iter().any(|call| matches!(
            call,
            AccountCall::Edit { text, .. } if text == "AI is off, promise"
        )));
        assert!(
            !lock(&account.calls)
                .iter()
                .any(|call| matches!(call, AccountCall::Delete { .. }))
        );
        let other = "09".repeat(32);
        host.execute(
            "delete_message",
            json!({"space": SPACE, "channel": CHANNEL, "message_id": other}),
        )
        .await
        .unwrap();

        // A new ask keeps the old card off limits too.
        *lock(&account.sent) = Some("02".repeat(32));
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let refused = host
            .execute(
                "delete_message",
                json!({"space": SPACE, "channel": CHANNEL, "message_id": card}),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Forbidden);
    }

    /// Review: a card a moderator deleted is posted again on `/ai-status` (and on the next
    /// decision); the old one joins the earlier cards.
    #[tokio::test]
    async fn a_deleted_card_is_posted_again() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let card_sends = || {
            lock(&account.calls)
                .iter()
                .filter(|call| {
                    matches!(call, AccountCall::Send { rich, .. } if rich.components.is_some())
                })
                .count()
        };
        // A lookup that sees nothing (failed, or out of the stored window) re-posts nothing.
        *lock(&account.sent) = Some("02".repeat(32));
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        assert_eq!(card_sends(), 1);
        assert_eq!(host.ai_consents()[SPACE].card, "01".repeat(32));
        // A card positively seen deleted is posted again; the deleted one needs no protection.
        *lock(&account.around) = Some(json!({"messages": [
            {"createOperationId": "01".repeat(32), "content": {"kind": "deleted"}}]}));
        lock(&host.ai_status_answered).clear();
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        let record = host.ai_consents()[SPACE].clone();
        assert_eq!(record.card, "02".repeat(32));
        assert!(record.past_cards.is_empty());
        assert_eq!(record.state, ConsentState::Asked);
        assert_eq!(card_sends(), 2);
        // A card still shown stays.
        *lock(&account.around) = Some(json!({"messages": [
            {"createOperationId": "02".repeat(32), "content": {"kind": "text"}}]}));
        lock(&host.ai_status_answered).clear();
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        assert_eq!(card_sends(), 2);
    }

    /// Review: an Allow on a card of the bot's earlier membership (kicked and back) is refused,
    /// so no record says Allowed while the check says no.
    #[tokio::test]
    async fn a_press_on_a_card_from_before_a_rejoin_is_refused() {
        let (host, account) = consent_host().await;
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let bot = account.account_id().unwrap();
        lock(&account.members).insert(bot.clone(), member_row(&bot, "Helper", false, false, "j9"));
        assert_eq!(
            pressed(&host, &account, ADMIN, ai_consent::ALLOW).await,
            BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
        );
        assert_eq!(host.ai_consents()[SPACE].state, ConsentState::Asked);
        assert_eq!(host.ai_consent(SPACE).await, AiConsent::NotAllowed);
    }

    /// The names in the last command list the host published (`None`: withdrawn or never).
    fn published(account: &crate::bot::fake::FakeAccount) -> Option<Vec<String>> {
        lock(&account.calls)
            .iter()
            .rev()
            .find_map(|call| match call {
                AccountCall::SetCommands { commands } => Some(
                    commands
                        .as_ref()
                        .map(|list| {
                            list.commands
                                .as_slice()
                                .iter()
                                .map(|command| command.name.as_str().to_owned())
                                .collect()
                        })
                        .unwrap_or_default(),
                ),
                _ => None,
            })
    }

    /// Registers `body`'s commands as the script and lets the publish window pass, so the
    /// newest list is published.
    async fn register(host: &BotHost, body: Value) {
        host.execute("register_commands", body).await.unwrap();
        settle(host).await;
    }

    /// Ends the current publish window and publishes what waits.
    async fn settle(host: &BotHost) {
        {
            let mut publish = lock(&host.publish);
            publish.0 = publish
                .0
                .map(|at| at.checked_sub(PUBLISH_EVERY).unwrap_or(at));
        }
        host.publish_pending_commands().await;
    }

    fn publishes(account: &crate::bot::fake::FakeAccount) -> usize {
        lock(&account.calls)
            .iter()
            .filter(|call| matches!(call, AccountCall::SetCommands { .. }))
            .count()
    }

    /// Follow-up review: a script that registers in a loop costs one signed profile revision per
    /// window, and the last list wins.
    #[tokio::test]
    async fn command_list_publishes_are_coalesced() {
        let (host, account) = consent_host().await;
        for n in 0..5 {
            host.execute(
                "register_commands",
                json!({"commands": [{"name": format!("c{n}"), "description": "x"}]}),
            )
            .await
            .unwrap();
        }
        assert_eq!(publishes(&account), 1);
        assert_eq!(published(&account), Some(vec!["c0".to_owned()]));
        // Nothing more is due inside the window.
        host.publish_pending_commands().await;
        assert_eq!(publishes(&account), 1);
        settle(&host).await;
        assert_eq!(publishes(&account), 2);
        assert_eq!(published(&account), Some(vec!["c4".to_owned()]));
        settle(&host).await;
        assert_eq!(publishes(&account), 2, "nothing waits any more");
    }

    /// Follow-up review: a script list the signed shape refuses still leaves the host's own
    /// commands published.
    #[tokio::test]
    async fn a_bad_script_list_still_publishes_the_hosts_commands() {
        let (host, account) = consent_host().await;
        host.set_ai_badge(true).await.unwrap();
        register(
            &host,
            json!({"commands": [{"name": "toggle", "description": "x", "options": [
                {"name": "on", "description": "x", "type": "boolean",
                 "choices": [{"name": "yes", "value": true}]}]}]}),
        )
        .await;
        assert_eq!(
            published(&account),
            Some(vec!["ai-off".into(), "ai-status".into()])
        );
    }

    /// Follow-up review: the earlier cards a Space keeps are bounded.
    #[tokio::test]
    async fn earlier_cards_are_bounded() {
        let (host, account) = consent_host().await;
        for n in 0..(ai_consent::MAX_PAST_CARDS + 4) {
            *lock(&account.sent) = Some(format!("{n:064x}"));
            host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
                .await
                .unwrap();
        }
        let record = host.ai_consents()[SPACE].clone();
        assert_eq!(record.past_cards.len(), ai_consent::MAX_PAST_CARDS);
        let newest = ai_consent::MAX_PAST_CARDS + 2;
        assert_eq!(
            record.past_cards.last().unwrap().card,
            format!("{newest:064x}")
        );
        assert_eq!(record.past_cards.last().unwrap().channel, CHANNEL);
        // The cards that fell out (the first three) were deleted by the host, oldest first.
        let deleted: Vec<String> = lock(&account.calls)
            .iter()
            .filter_map(|call| match call {
                AccountCall::Delete { id, channel, .. } if channel == CHANNEL => Some(id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            deleted,
            (0..3_u32).map(|n| format!("{n:064x}")).collect::<Vec<_>>()
        );
        assert!(!host.consents.is_card(&format!("{:064x}", 0)));
        assert!(host.consents.is_card(&format!("{:064x}", 3)));
    }

    /// Follow-up review: a fallen-out card whose delete fails stays protected and is deleted
    /// again on the next consent event or `/ai-status`; it leaves protection only once the delete
    /// succeeds or the card is seen deleted.
    #[tokio::test]
    async fn a_card_whose_delete_failed_stays_protected_until_gone() {
        let (host, account) = consent_host().await;
        account
            .fail_delete
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for n in 0..(ai_consent::MAX_PAST_CARDS + 2) {
            *lock(&account.sent) = Some(format!("{n:064x}"));
            host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
                .await
                .unwrap();
        }
        // The current card is the one presses in this file name.
        *lock(&account.sent) = Some("01".repeat(32));
        host.ask_ai_consent(SPACE, Some(CHANNEL.into()))
            .await
            .unwrap();
        let first = format!("{:064x}", 0);
        let second = format!("{:064x}", 1);
        let record = host.ai_consents()[SPACE].clone();
        assert_eq!(record.past_cards.len(), ai_consent::MAX_PAST_CARDS);
        assert_eq!(
            record
                .pending_delete
                .iter()
                .map(|past| past.card.clone())
                .collect::<Vec<_>>(),
            [first.clone(), second.clone()]
        );
        let refused = host
            .execute(
                "edit_message",
                json!({"space": SPACE, "channel": CHANNEL, "message_id": first, "text": "x"}),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Forbidden);

        // `/ai-status` tries again: the first is seen deleted already, the second still fails.
        *lock(&account.around) = Some(json!({"messages": [
            {"createOperationId": first, "content": {"kind": "deleted"}}]}));
        assert!(host.host_command(&command(MEMBER, "/ai-status")).await);
        let record = host.ai_consents()[SPACE].clone();
        assert_eq!(record.pending_delete.len(), 1);
        assert_eq!(record.pending_delete[0].card, second);
        assert!(host.consents.is_card(&second));

        // The next consent event deletes it for good.
        account
            .fail_delete
            .store(false, std::sync::atomic::Ordering::Relaxed);
        pressed(&host, &account, ADMIN, ai_consent::ALLOW).await;
        assert!(host.ai_consents()[SPACE].pending_delete.is_empty());
        assert!(!host.consents.is_card(&second));
        assert!(lock(&account.calls).iter().any(|call| matches!(
            call,
            AccountCall::Delete { id, .. } if id == &second
        )));
    }

    /// Follow-up review: interactions are handled in the order they arrive, by one worker.
    #[tokio::test]
    async fn interactions_are_answered_in_order() {
        let (host, account) = host().await;
        let events = tokio::spawn(Arc::clone(&host).run_events());
        // Let the loop subscribe first.
        for _ in 0..200 {
            if account.interactions.receiver_count() > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Fewer than the fake's broadcast capacity (16), so none lags.
        for n in 0..12_u8 {
            let mut event = press(MEMBER, "vote:yes");
            event.call_id = [n; 16];
            account.interactions.send(event).unwrap();
        }
        for _ in 0..400 {
            if lock(&account.replies).len() >= 12 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let order: Vec<u8> = lock(&account.replies)
            .iter()
            .map(|reply| reply.2[0])
            .collect();
        assert_eq!(order, (0..12).collect::<Vec<u8>>());
        events.abort();
    }

    /// The AI badge is the profile flag, kept by the host across restarts, and while it shows the
    /// host publishes `/ai-off` and `/ai-status` first in the bot's command list, so members'
    /// pickers suggest them; the script's own commands follow and cannot take their names.
    #[tokio::test]
    async fn an_ai_operated_bot_publishes_the_hosts_commands_first() {
        let (host, account) = consent_host().await;
        register(
            &host,
            json!({"commands": [{"name": "roll", "description": "Roll a die"}]}),
        )
        .await;
        assert_eq!(published(&account), Some(vec!["roll".to_owned()]));

        host.set_ai_badge(true).await.unwrap();
        assert!(lock(&account.calls).contains(&AccountCall::SetAiOperated { enabled: true }));
        assert_eq!(
            published(&account),
            Some(vec!["ai-off".into(), "ai-status".into(), "roll".into()])
        );
        // A new registration keeps the host's commands in front; the script cannot take them.
        register(
            &host,
            json!({"commands": [{"name": "flip", "description": ""}]}),
        )
        .await;
        assert_eq!(
            published(&account),
            Some(vec!["ai-off".into(), "ai-status".into(), "flip".into()])
        );
        assert!(
            host.execute(
                "register_commands",
                json!({"commands": [{"name": "ai-status", "description": "mine"}]}),
            )
            .await
            .is_err()
        );
        // A full script list leaves room for the host's two.
        let many: Vec<Value> = (0..protocol::MAX_COMMANDS)
            .map(|n| json!({"name": format!("c{n}"), "description": "x"}))
            .collect();
        register(&host, json!({"commands": many})).await;
        let names = published(&account).unwrap();
        assert_eq!(names.len(), protocol::MAX_COMMANDS);
        assert_eq!(names[..2], ["ai-off", "ai-status"]);

        // The badge survives a restart of the host; turning it off drops the host's commands.
        let reopened = BotHost::new("echo", account.clone(), Limits::default());
        assert!(reopened.consents.badge());
        register(
            &host,
            json!({"commands": [{"name": "roll", "description": "Roll a die"}]}),
        )
        .await;
        host.set_ai_badge(false).await.unwrap();
        assert!(lock(&account.calls).contains(&AccountCall::SetAiOperated { enabled: false }));
        assert_eq!(published(&account), Some(vec!["roll".to_owned()]));
        register(&host, json!({"commands": []})).await;
        assert!(
            lock(&account.calls)
                .iter()
                .rev()
                .any(|call| matches!(call, AccountCall::SetCommands { commands: None }))
        );
    }

    #[tokio::test]
    async fn an_interaction_reply_uses_the_events_sender_and_its_closed_codes() {
        let (host, account) = host().await;
        let room = "11".repeat(32);
        let sender = "22".repeat(32);
        let call = "33".repeat(16);
        host.execute(
            "interaction_reply",
            json!({"space": room, "sender": sender, "call_id": call, "ack": true}),
        )
        .await
        .unwrap();
        host.execute(
            "interaction_reply",
            json!({"space": room, "sender": sender, "call_id": call,
                "error": "forbidden"}),
        )
        .await
        .unwrap();
        host.execute(
            "interaction_reply",
            json!({"space": room, "sender": sender, "call_id": call,
                "ephemeral": {"text": "only you", "embeds": [{"description": "card"}]}}),
        )
        .await
        .unwrap();
        host.execute(
            "interaction_reply",
            json!({"space": room, "sender": sender, "call_id": call,
                "result": {"points": 14}}),
        )
        .await
        .unwrap();
        {
            let replies = lock(&account.replies);
            assert_eq!(replies.len(), 4);
            assert_eq!(replies[0].0, RoomId::from_bytes([0x11; 32]));
            assert_eq!(replies[0].1, AccountId::from_bytes([0x22; 32]));
            assert_eq!(replies[0].2, [0x33; 16]);
            assert_eq!(replies[0].3, BotReplyAnswer::Ack);
            assert_eq!(
                replies[1].3,
                BotReplyAnswer::Error(BotReplyError::FORBIDDEN)
            );
            assert!(matches!(
                &replies[2].3,
                BotReplyAnswer::Ephemeral { text: Some(text), embeds }
                    if text == "only you" && embeds.len() == 1
            ));
            assert_eq!(
                replies[3].3,
                BotReplyAnswer::YappResult(HostValue::Map(vec![(
                    "points".to_owned(),
                    HostValue::Integer(14)
                )]))
            );
        }

        for bad in [
            json!({"space": room, "sender": sender, "call_id": call}),
            json!({"space": room, "sender": sender, "call_id": call,
                "ack": true, "error": "internal"}),
            json!({"space": room, "sender": sender, "call_id": call, "error": "nope"}),
            json!({"space": "nope", "sender": sender, "call_id": call, "ack": true}),
            json!({"space": room, "sender": sender, "call_id": "nope", "ack": true}),
            json!({"space": room, "sender": sender, "call_id": call,
                "result": {"a": {"b": {"c": {"d": {"e": {"f": {"g": {"h": {"i": 1}}}}}}}}}}),
            json!({"space": room, "sender": sender, "call_id": call,
                "result": {"__proto__": 1}}),
            json!({"space": room, "sender": sender, "call_id": call,
                "result": {"text": "x".repeat(70 * 1024)}}),
            json!({"space": room, "sender": sender, "call_id": call,
                "ephemeral": {"embeds": [{"description": "card", "thumbnail": 0}]}}),
        ] {
            assert_eq!(
                host.execute("interaction_reply", bad.clone())
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::Invalid,
                "{bad}"
            );
        }
        assert_eq!(lock(&account.replies).len(), 4);
    }

    #[tokio::test]
    async fn status_carries_the_host_interaction_counts() {
        let (host, account) = host().await;
        {
            let mut status = lock(&account.host_status);
            status.received = 3;
            status.delivered = 2;
            status.replied = 1;
            status.timed_out = 1;
            status.refused.insert("unknown_method", 2);
            status.methods.insert(
                "draw".into(),
                hub_app::BotMethodCounts {
                    calls: 4,
                    refused: 1,
                    rate_limited: 2,
                },
            );
        }
        let status = host.execute("status", json!({})).await.unwrap();
        assert_eq!(status["interactions"]["received"], 3);
        assert_eq!(status["interactions"]["delivered"], 2);
        assert_eq!(status["interactions"]["replied"], 1);
        assert_eq!(status["interactions"]["timed_out"], 1);
        assert_eq!(status["interactions"]["refused"]["unknown_method"], 2);
        assert_eq!(status["interactions"]["methods"]["draw"]["calls"], 4);
        assert_eq!(status["interactions"]["methods"]["draw"]["rate_limited"], 2);
    }

    #[test]
    fn interaction_events_take_the_protocol_shape() {
        let event = BotInteractionEvent {
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: hub_core::ids::RoomChannelId::from_bytes([2; 32]),
            call_id: [3; 16],
            sender: AccountId::from_bytes([4; 32]),
            sender_device: hub_core::ids::DeviceId::from_bytes([5; 32]),
            roles: vec![hub_core::ids::RoomOperationId::from_bytes([6; 32])],
            kind: BotInteractionEventKind::YappCall {
                message: hub_core::ids::RoomOperationId::from_bytes([7; 32]),
                instance: [8; 16],
                sender_addr: "aa".repeat(32),
                method: "draw".into(),
                params: HostValue::Map(vec![("n".into(), HostValue::Integer(7))]),
            },
        };
        let value = interaction_event(&event);
        assert_eq!(value["event"], "interaction");
        assert_eq!(value["kind"], "yapp_call");
        assert_eq!(value["space"], "01".repeat(32));
        assert_eq!(value["channel"], "02".repeat(32));
        assert_eq!(value["call_id"], "03".repeat(16));
        assert_eq!(value["sender"], "04".repeat(32));
        assert_eq!(value["sender_device"], "05".repeat(32));
        assert_eq!(value["roles"][0], "06".repeat(32));
        assert_eq!(value["message"], "07".repeat(32));
        assert_eq!(value["instance"], "08".repeat(16));
        assert_eq!(value["sender_addr"], "aa".repeat(32));
        assert_eq!(value["params"]["n"], 7);

        let press = BotInteractionEvent {
            kind: BotInteractionEventKind::Component {
                message: hub_core::ids::RoomOperationId::from_bytes([7; 32]),
                custom_id: "vote:yes".into(),
                values: vec!["2".into()],
            },
            ..event
        };
        let value = interaction_event(&press);
        assert_eq!(value["kind"], "component");
        assert_eq!(value["custom_id"], "vote:yes");
        assert_eq!(value["values"][0], "2");
    }

    /// A Yapp account with `total` updates, served in `limit`-sized pages.
    struct YappAccount {
        dir: PathBuf,
        total: u64,
        carry_rows: u64,
        readable: bool,
    }

    use crate::account::MirrorFiles;

    impl BotAccount for YappAccount {
        fn account_id(&self) -> Option<String> {
            Some("ab".repeat(32))
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<hub_app::StateInvalidation> {
            tokio::sync::broadcast::channel(1).0.subscribe()
        }
        fn set_mirror_file_modes(&self, _modes: &BTreeMap<String, MirrorFiles>) {}
        fn data_dir(&self) -> PathBuf {
            self.dir.clone()
        }
        fn subscribe_owner_packets(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::bot_owner::BotOwnerPacket> {
            tokio::sync::broadcast::channel(1).0.subscribe()
        }
        fn subscribe_bot_add_calls(
            &self,
        ) -> tokio::sync::mpsc::UnboundedReceiver<hub_app::BotAddCall> {
            tokio::sync::mpsc::unbounded_channel().1
        }
        fn subscribe_yapp_updates(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::webxdc::WebxdcUpdateNotice> {
            tokio::sync::broadcast::channel(1).0.subscribe()
        }
        fn subscribe_bot_interactions(
            &self,
        ) -> tokio::sync::broadcast::Receiver<hub_app::BotInteractionEvent> {
            tokio::sync::broadcast::channel(1).0.subscribe()
        }
        fn declare_bot_host(&self, _declarations: hub_app::BotHostDeclarations) {}
        fn reply_bot_interaction(
            &self,
            _room_id: hub_core::ids::RoomId,
            _sender: hub_core::ids::AccountId,
            _call_id: hub_core::bot_interaction::BotCallId,
            _answer: hub_app::BotReplyAnswer,
        ) -> Result<(), AccountError> {
            Ok(())
        }
        fn bot_host_status(&self) -> hub_app::BotHostStatus {
            hub_app::BotHostStatus::default()
        }
        fn call(&self, call: AccountCall) -> BoxFuture<'_, Result<Value, AccountError>> {
            let answer = match call {
                AccountCall::Channels { .. } if self.readable => {
                    json!({"channels": [{"channelId": "c", "name": "general"}]})
                }
                AccountCall::Channels { .. } => json!({"channels": []}),
                AccountCall::Yapps => json!({"yapps": [{"instance": "i", "serial": self.total}]}),
                AccountCall::YappUpdates {
                    after_serial,
                    limit,
                    ..
                } => {
                    let rows: Vec<(u64, bool)> = (after_serial + 1..=self.total)
                        .take(limit)
                        .map(|serial| (serial, serial > self.carry_rows))
                        .collect();
                    let page_rows = rows.len();
                    let page_last_serial = rows.last().map_or(after_serial, |(serial, _)| *serial);
                    let updates: Vec<Value> = rows
                        .into_iter()
                        .filter(|(_, real)| *real)
                        .map(|(serial, _)| {
                            json!({
                                "local_serial": serial,
                                "serial": serial + 1000,
                                "sender": "bb".repeat(32),
                                "sender_addr": "cc".repeat(32),
                                "payload": {"type": "n", "n": serial},
                            })
                        })
                        .collect();
                    json!({
                        "instance": "i",
                        "space": "s",
                        "channel": "c",
                        "latest_serial": self.total,
                        "page_last_serial": page_last_serial,
                        "page_rows": page_rows,
                        "updates": updates,
                    })
                }
                _ => json!({}),
            };
            Box::pin(async move { Ok(answer) })
        }
    }

    async fn yapp_host(total: u64, readable: bool) -> Arc<BotHost> {
        yapp_host_with_carries(total, 0, readable).await
    }

    async fn yapp_host_with_carries(total: u64, carry_rows: u64, readable: bool) -> Arc<BotHost> {
        let root = tempfile::tempdir().unwrap().keep();
        let account = Arc::new(YappAccount {
            dir: root,
            total,
            carry_rows,
            readable,
        });
        BotHost::new("yapp", account, Limits::default())
    }

    /// Every event a read hands over, to a script that takes them all.
    async fn read_all(host: &BotHost, seen: &mut BTreeMap<String, u64>) -> Vec<Routed> {
        let mut events = Vec::new();
        assert!(
            host.read_yapp("i", seen, &mut |event| {
                events.push(event);
                true
            })
            .await
        );
        events
    }

    /// A script whose queue is full takes the rest later: the cursor stays before the first
    /// event it did not take, whatever page that was on.
    #[tokio::test]
    async fn a_full_script_queue_leaves_the_rest_for_the_next_read() {
        let host = yapp_host(120, true).await;
        let mut seen = BTreeMap::new();
        let mut taken: Vec<u64> = Vec::new();
        for (room, cursor, done) in [(70, 70, false), (0, 70, false), (100, 120, true)] {
            let mut room = room;
            let finished = host
                .read_yapp("i", &mut seen, &mut |event| {
                    if room == 0 {
                        return false;
                    }
                    room -= 1;
                    taken.push(event.event["serial"].as_u64().unwrap());
                    true
                })
                .await;
            assert_eq!(finished, done);
            assert_eq!(seen.get("i").copied(), Some(cursor));
        }
        assert_eq!(taken, (1..=120).collect::<Vec<_>>());
    }

    /// Missed notices are told apart from a drained queue, and the Yapps that moved meanwhile
    /// are found by their heads.
    #[tokio::test]
    async fn missed_notices_find_the_yapps_that_moved() {
        let (sender, mut receiver) = tokio::sync::broadcast::channel(2);
        for instance in 1..=4_u8 {
            sender
                .send(hub_app::webxdc::WebxdcUpdateNotice {
                    account: hub_core::ids::AccountId::from_bytes([7; 32]),
                    instance: [instance; 16],
                })
                .unwrap();
        }
        let mut dirty = BTreeSet::new();
        assert!(drain_yapp_notices(&mut receiver, &mut dirty));
        assert_eq!(dirty.len(), 2, "what was not missed is read as ever");
        assert!(!drain_yapp_notices(&mut receiver, &mut dirty));

        let host = yapp_host(120, true).await;
        let seen = |serial| BTreeMap::from([("i".to_owned(), serial)]);
        assert_eq!(host.moved_yapps(&seen(119)).await.unwrap(), ["i"]);
        assert!(host.moved_yapps(&seen(120)).await.unwrap().is_empty());
        assert_eq!(host.moved_yapps(&BTreeMap::new()).await.unwrap(), ["i"]);
    }

    /// A1: a burst over the page size is read page by page, in order, without losing any.
    #[tokio::test]
    async fn a_yapp_burst_is_read_to_the_end() {
        let host = yapp_host(120, true).await;
        let mut seen = BTreeMap::new();
        let events = read_all(&host, &mut seen).await;
        assert_eq!(events.len(), 120);
        assert_eq!(seen["i"], 120);
        for (index, event) in events.iter().enumerate() {
            let serial = index as u64 + 1;
            assert_eq!(event.event["serial"], serial);
            assert_eq!(event.event["author_serial"], serial + 1000);
            assert_eq!(event.event["sender_addr"], "cc".repeat(32));
            assert_eq!(event.event["payload"]["n"], serial);
        }
    }

    /// A1 residue: a full page of filtered carry rows does not jump past the real updates after
    /// them.
    #[tokio::test]
    async fn a_page_of_carry_rows_does_not_skip_real_updates() {
        let host = yapp_host_with_carries(60, 50, true).await;
        let mut seen = BTreeMap::new();
        let events = read_all(&host, &mut seen).await;
        assert_eq!(events.len(), 10);
        assert_eq!(events[0].event["serial"], 51);
        assert_eq!(events[9].event["serial"], 60);
        assert_eq!(seen["i"], 60);
    }

    /// A3: a revoked channel read stops the events and still advances the cursor.
    #[tokio::test]
    async fn a_yapp_without_channel_access_emits_nothing() {
        let host = yapp_host(120, false).await;
        let mut seen = BTreeMap::new();
        let events = read_all(&host, &mut seen).await;
        assert!(events.is_empty());
        assert_eq!(seen["i"], 120);
    }

    /// A5: notices for one instance coalesce into one pending read.
    #[tokio::test]
    async fn webxdc_notices_coalesce_per_instance() {
        let (sender, mut receiver) = tokio::sync::broadcast::channel(16);
        for instance in [1_u8, 1, 2, 1, 2] {
            sender
                .send(hub_app::webxdc::WebxdcUpdateNotice {
                    account: hub_core::ids::AccountId::from_bytes([7; 32]),
                    instance: [instance; 16],
                })
                .unwrap();
        }
        let mut dirty = BTreeSet::new();
        assert!(!drain_yapp_notices(&mut receiver, &mut dirty));
        assert_eq!(dirty.len(), 2);
        assert!(dirty.contains(&data_encoding::HEXLOWER.encode(&[1; 16])));
        assert!(dirty.contains(&data_encoding::HEXLOWER.encode(&[2; 16])));
    }

    /// R7-5: a stop clears the script's own temporary folder, without DAC override.
    #[tokio::test]
    async fn stopping_a_bot_clears_its_temporary_folder() {
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        let host = BotHost::new("tmp", account, Limits::default());
        let tmp = root.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("leftover"), b"x").unwrap();
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        std::fs::write(tmp.join("sub/leftover"), b"x").unwrap();
        host.start(supervisor::Spec {
            name: "tmp".into(),
            program: "/nonexistent/yappers-test-program".into(),
            args: Vec::new(),
            dir: root.clone(),
            env: Vec::new(),
            tmp: Some(tmp.clone()),
            bots_dir: None,
            config_dir: None,
        });
        host.stop();
        assert_eq!(
            std::fs::read_dir(&tmp).unwrap().count(),
            0,
            "the script's temporary folder is empty"
        );
    }

    /// R7-2 (Linux, root or CAP_SETUID): stopping a bot kills every process of its user, not
    /// only the shell that forked the sleeper.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stopping_a_bot_kills_every_process_of_its_script_user() {
        use std::os::unix::process::CommandExt;
        fn processes_of_uid(uid: u32) -> Vec<u32> {
            let Ok(entries) = std::fs::read_dir("/proc") else {
                return Vec::new();
            };
            entries
                .flatten()
                .filter_map(|entry| {
                    let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
                    let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
                    let line = status.lines().find(|line| line.starts_with("Uid:"))?;
                    (line.split_whitespace().nth(1)?.parse::<u32>().ok()? == uid).then_some(pid)
                })
                .collect()
        }
        let uid = 60_000 + (std::process::id() % 1_000);
        let run_as = supervisor::RunAs { uid, gid: uid };
        if std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("true")
            .uid(uid)
            .gid(uid)
            .status()
            .is_err()
        {
            eprintln!("skipped: no CAP_SETUID to start a process as uid {uid}");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let account = crate::bot::fake::FakeAccount::new(root.path());
        let host = BotHost::new(
            "sleeper",
            account,
            supervisor::Limits {
                run_as: Some(run_as),
                ..supervisor::Limits::default()
            },
        );
        host.start(supervisor::Spec {
            name: "sleeper".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "(sleep 300 &)".into()],
            dir: root.path().to_path_buf(),
            env: Vec::new(),
            tmp: None,
            bots_dir: None,
            config_dir: None,
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while processes_of_uid(uid).is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            !processes_of_uid(uid).is_empty(),
            "the sleeper should run as uid {uid}"
        );
        host.stop();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !processes_of_uid(uid).is_empty() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            processes_of_uid(uid).is_empty(),
            "a process of uid {uid} survived stop"
        );
    }

    #[tokio::test]
    async fn a_channel_name_filter_resolves_against_the_spaces() {
        let root = tempfile::tempdir().unwrap().keep();
        let account = crate::bot::fake::FakeAccount::new(&root);
        let host = BotHost::new("echo", account, Limits::default());
        // The fake answers Spaces with no list, so every name is unknown.
        assert_eq!(
            host.execute("subscribe", json!({"channels": ["general"]}))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn an_ai_run_command_keeps_the_asking_messages_thread() {
        let (host, _account) = host().await;
        let mut events = host.attach_test_script();
        host.execute(
            "register_commands",
            json!({"commands": [{"name": "chess"}]}),
        )
        .await
        .unwrap();
        let thread = "0a".repeat(32);
        let dto = json!({"createOperationId": "77".repeat(32), "authorAccountId": MEMBER,
            "createdAtMs": crate::events::now_ms(), "threadId": thread,
            "content": {"text": "@Helper chess"}});
        host.run_command(SPACE, CHANNEL, &dto, "Mel", "/chess")
            .await
            .unwrap();
        assert_eq!(events.try_recv().unwrap()["thread"], json!(thread));
    }
}
