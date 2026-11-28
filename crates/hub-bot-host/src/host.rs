//! One bot's host: its account, its script (when one is set), its key-value store and its log.
//! It routes the account's events to the script and executes what the script asks as that
//! account. A bot is a normal member: every action is checked by the Space's roles, pacing,
//! timeouts and AutoMod, and a refusal comes back as its protocol error.
use crate::account::{AccountCall, AccountError, BotAccount, BoxFuture};
use crate::events::{EventSource, Routed};
use crate::kv::{KvError, KvStore};
use crate::logs::LogRing;
use crate::protocol::{self, ErrorCode, Refusal, SlashCommand};
use crate::supervisor::{self, Handle, Host, Limits, Spec};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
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
const MAX_MEMBERS_PAGE: u64 = 500;
const MAX_FILES: usize = 10;
/// Request latencies kept for the percentiles `status` reports.
const LATENCIES: usize = 4_096;

struct Running {
    handle: Handle,
    dir: PathBuf,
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
    latencies: Mutex<VecDeque<Duration>>,
    limits: Limits,
    /// Stopped scripts that could not be killed (`status` shows it).
    stop_failures: std::sync::atomic::AtomicU64,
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

/// A file a bot sends: a path inside its own folder (relative or absolute), that exists.
pub fn bot_file(dir: &Path, path: &str) -> Result<PathBuf, Refusal> {
    let joined = dir.join(path);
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

impl BotHost {
    /// The limits its script runs under (the run-as user among them).
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The host of `account`'s bot; its kv store and log live sealed in the account's folder.
    pub fn new(name: &str, account: Arc<dyn BotAccount>, limits: Limits) -> Arc<Self> {
        let dir = account.data_dir();
        Arc::new(Self {
            name: name.to_owned(),
            kv: KvStore::open(&dir),
            logs: LogRing::open(&dir),
            account,
            running: Mutex::new(None),
            commands: Mutex::new(Vec::new()),
            invocations: Mutex::new(VecDeque::new()),
            latencies: Mutex::new(VecDeque::new()),
            limits,
            stop_failures: std::sync::atomic::AtomicU64::new(0),
        })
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
        self.logs.append(&format!("start {}", spec.program));
        let handle =
            supervisor::spawn(spec, self.limits.clone(), Arc::clone(self) as Arc<dyn Host>);
        if let Some(old) = lock(&self.running).replace(Running { handle, dir }) {
            old.handle.stop();
        }
        lock(&self.commands).clear();
    }

    pub fn stop(&self) {
        if let Some(running) = lock(&self.running).take() {
            running.handle.stop();
            self.logs.append("stop");
        }
        lock(&self.commands).clear();
        let _ = self.kv.flush();
        let _ = self.logs.flush();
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
        })
    }

    /// Reads changes and hands their events to the script until the account's changes end.
    pub async fn run_events(self: Arc<Self>) {
        let mut changes = self.account.subscribe();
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
        let mut flush = tokio::time::interval(crate::kv::FLUSH_EVERY);
        loop {
            tokio::select! {
                _ = flush.tick() => {
                    self.kv.flush_if_due();
                    continue;
                }
                routed = source.next(self.account.as_ref(), &mut changes, None) => {
                    let Some(routed) = routed else { return };
                    if !self.is_running() {
                        continue;
                    }
                    for event in routed {
                        self.dispatch(event);
                    }
                }
            }
        }
    }

    /// Hands `routed` to the script: a new message naming a registered slash command arrives
    /// as `command`, everything else as it is.
    pub fn dispatch(&self, routed: Routed) {
        let own = self.account.account_id();
        if routed.actor.is_some() && routed.actor == own {
            return;
        }
        let running = lock(&self.running);
        let Some(running) = running.as_ref() else {
            return;
        };
        let invocation = routed.text.as_deref().and_then(|text| {
            let rest = text.strip_prefix('/')?;
            let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            Some((name.to_owned(), args.trim().to_owned()))
        });
        // SEAM (lane feat/bot-account-flag): a message carrying the structured invocation ext
        // field gives `{bot, name, options}` directly; read it here, before the text fallback.
        let commands = lock(&self.commands).clone();
        let registered = invocation
            .as_ref()
            .and_then(|(name, args)| Some((commands.iter().find(|c| &c.name == name)?, args)));
        let Some((registered, args)) = registered else {
            running.handle.send_event(routed.event);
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

    async fn call(&self, call: AccountCall) -> Result<Value, Refusal> {
        self.account.call(call).await.map_err(refused)
    }

    /// The app's own id of the message created by `id`.
    async fn message_id(&self, space: &str, channel: &str, id: &str) -> Result<String, Refusal> {
        let around = self
            .call(AccountCall::MessageAround {
                space: space.to_owned(),
                channel: channel.to_owned(),
                id: id.to_owned(),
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

    fn kv_refused(error: KvError) -> Refusal {
        match error {
            KvError::Quota => Refusal::new(ErrorCode::Quota, "the bot's store is full (1 MiB)"),
            KvError::Invalid(reason) => Refusal::invalid(reason),
        }
    }

    async fn execute(&self, kind: &str, body: Value) -> Result<Value, Refusal> {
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
                if text_body.is_empty() && files.is_empty() && sticker.is_none() {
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
                    })
                    .await?;
                Ok(json!({"message_id": sent["message_id"]}))
            }
            "edit_message" => {
                self.call(AccountCall::Edit {
                    space: text(&body, "space")?.to_owned(),
                    channel: text(&body, "channel")?.to_owned(),
                    id: text(&body, "message_id")?.to_owned(),
                    text: text(&body, "text")?.to_owned(),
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
                // SEAM (lane feat/bot-account-flag): publish the signed command-list record
                // with the bot's member card here, so every client can offer autocomplete.
                let count = commands.len();
                *lock(&self.commands) = commands;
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
                let value = self.kv.get(text(&body, "key")?).map_err(Self::kv_refused)?;
                Ok(json!({"value": value}))
            }
            "kv_set" => {
                if body.get("value").is_none() {
                    return Err(Refusal::invalid("value is required"));
                }
                self.kv
                    .set(text(&body, "key")?, body["value"].clone())
                    .map_err(Self::kv_refused)?;
                Ok(json!({}))
            }
            "kv_delete" => {
                let deleted = self
                    .kv
                    .delete(text(&body, "key")?)
                    .map_err(Self::kv_refused)?;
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
            other => Err(Refusal::invalid(format!("unknown request {other}"))),
        }
    }
}

impl Host for BotHost {
    fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
        let bot = bot.to_owned();
        Box::pin(async move {
            let spaces: Vec<Value> = self
                .account
                .call(AccountCall::Spaces)
                .await
                .ok()
                .and_then(|list| list["spaces"].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .map(|space| json!({"id": space["spaceId"], "name": space["name"]}))
                .collect();
            protocol::hello(
                &bot,
                &self.account.account_id().unwrap_or_default(),
                Value::Array(spaces),
            )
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
