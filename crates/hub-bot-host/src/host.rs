//! The bots' host: routes events to the bots that watch a Space, and executes what they ask as
//! the server's account. A bot is a normal member: every action is checked by the Space's
//! roles, pacing, timeouts and AutoMod, and a refusal comes back as its protocol error.
use super::events::{EventSource, Routed};
use super::protocol::{self, ErrorCode, Refusal, SlashCommand};
use super::supervisor::{self, BoxFuture, Handle, Host, Limits, Spec};
use hub_desktop_lib::server::{ServerAccount, ServerError};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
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

struct Running {
    handle: Handle,
    /// Empty: every Space the server is in.
    spaces: BTreeSet<String>,
    dir: PathBuf,
}

/// The bots of one server and what they registered.
pub struct Runtime {
    account: Arc<ServerAccount>,
    bots: Mutex<BTreeMap<String, Running>>,
    commands: Mutex<BTreeMap<String, Vec<SlashCommand>>>,
    invocations: Mutex<VecDeque<(String, String)>>,
    limits: Limits,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn refused(error: ServerError) -> Refusal {
    Refusal::new(ErrorCode::from_app(error.code()), error.code().to_owned())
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

impl Runtime {
    pub fn new(account: Arc<ServerAccount>, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            account,
            bots: Mutex::new(BTreeMap::new()),
            commands: Mutex::new(BTreeMap::new()),
            invocations: Mutex::new(VecDeque::new()),
            limits,
        })
    }

    /// Starts (or restarts) `spec` for `spaces`.
    pub fn start(self: &Arc<Self>, spec: Spec, spaces: BTreeSet<String>) {
        let name = spec.name.clone();
        let dir = spec.dir.clone();
        let handle =
            supervisor::spawn(spec, self.limits.clone(), Arc::clone(self) as Arc<dyn Host>);
        if let Some(old) = lock(&self.bots).insert(
            name.clone(),
            Running {
                handle,
                spaces,
                dir,
            },
        ) {
            old.handle.stop();
        }
        lock(&self.commands).remove(&name);
    }

    pub fn stop(&self, name: &str) {
        if let Some(running) = lock(&self.bots).remove(name) {
            running.handle.stop();
        }
        lock(&self.commands).remove(name);
    }

    pub fn names(&self) -> Vec<String> {
        lock(&self.bots).keys().cloned().collect()
    }

    /// Each running bot's starts and dropped events.
    pub fn counters(&self) -> BTreeMap<String, (u64, u64)> {
        lock(&self.bots)
            .iter()
            .map(|(name, running)| (name.clone(), running.handle.counters()))
            .collect()
    }

    /// The Spaces any bot watches; `None` when one watches every Space.
    pub fn watched(&self) -> Option<BTreeSet<String>> {
        let bots = lock(&self.bots);
        let mut all = BTreeSet::new();
        for running in bots.values() {
            if running.spaces.is_empty() {
                return None;
            }
            all.extend(running.spaces.iter().cloned());
        }
        Some(all)
    }

    /// Reads changes and hands their events to the bots until the account's changes end.
    pub async fn run_events(self: Arc<Self>) {
        let mut changes = self.account.subscribe();
        let mut source = EventSource::new(self.account.account_id());
        let primed = match self.watched() {
            Some(spaces) => spaces,
            None => self.space_ids().await,
        };
        source.prime(&self.account, &primed).await;
        loop {
            if lock(&self.bots).is_empty() {
                // Nothing to read for: wait for the next change without reading.
                if changes.recv().await.is_err() {
                    return;
                }
                continue;
            }
            let watched = self.watched();
            let Some(routed) = source
                .next(&self.account, &mut changes, watched.as_ref())
                .await
            else {
                return;
            };
            for event in routed {
                self.dispatch(event);
            }
        }
    }

    async fn space_ids(&self) -> BTreeSet<String> {
        self.account
            .spaces()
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
            .unwrap_or_default()
    }

    /// Hands `routed` to each bot of its Space: a new message naming a bot's registered slash
    /// command goes to that bot as `command`, and to the others as `message_created`.
    pub fn dispatch(&self, routed: Routed) {
        let own = self.account.account_id();
        if routed.actor.is_some() && routed.actor == own {
            return;
        }
        let invocation = routed.text.as_deref().and_then(|text| {
            let rest = text.strip_prefix('/')?;
            let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            Some((name.to_owned(), args.trim().to_owned()))
        });
        // SEAM (lane feat/bot-account-flag): a message carrying the structured invocation ext
        // field gives `{bot, name, options}` directly; read it here, before the text fallback.
        let commands = lock(&self.commands).clone();
        let bots = lock(&self.bots);
        for (bot, running) in bots.iter() {
            if !running.spaces.is_empty() && !running.spaces.contains(&routed.space) {
                continue;
            }
            let command = invocation.as_ref().and_then(|(name, args)| {
                let registered = commands.get(bot)?.iter().find(|c| &c.name == name)?;
                Some((registered, args))
            });
            let Some((registered, args)) = command else {
                running.handle.send_event(routed.event.clone());
                continue;
            };
            let mut event = routed.event.clone();
            event["event"] = json!("command");
            event["name"] = json!(registered.name);
            event["args"] = json!(args);
            event["invoker"] = event["message"]["author"]["account"].clone();
            match protocol::parse_invocation(registered, args) {
                Ok(options) => event["options"] = Value::Object(options),
                Err(reason) => {
                    event["options"] = json!({});
                    event["invalid"] = json!(reason);
                }
            }
            if let (Some(id), Some(invoker)) =
                (event["message"]["id"].as_str(), event["invoker"].as_str())
            {
                let mut invocations = lock(&self.invocations);
                if invocations.len() >= INVOCATIONS {
                    invocations.pop_front();
                }
                invocations.push_back((id.to_owned(), invoker.to_owned()));
            }
            running.handle.send_event(event);
        }
    }

    fn invoker(&self, message: &str) -> Option<String> {
        lock(&self.invocations)
            .iter()
            .rev()
            .find(|(id, _)| id == message)
            .map(|(_, invoker)| invoker.clone())
    }

    fn dir(&self, bot: &str) -> Option<PathBuf> {
        lock(&self.bots).get(bot).map(|running| running.dir.clone())
    }

    /// The app's own id of the message created by `id`.
    async fn message_id(&self, space: &str, channel: &str, id: &str) -> Result<String, Refusal> {
        let around = self
            .account
            .message_around(space.to_owned(), channel.to_owned(), id.to_owned())
            .await
            .map_err(refused)?;
        around["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| m["createOperationId"].as_str() == Some(id))
            .and_then(|m| m["messageId"].as_str().map(str::to_owned))
            .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "no such message"))
    }

    async fn execute(&self, bot: &str, kind: &str, body: Value) -> Result<Value, Refusal> {
        let account = &self.account;
        match kind {
            "send_message" => {
                let text_body = body["text"].as_str().unwrap_or_default().to_owned();
                if body["ephemeral"] == true {
                    let invocation = text(&body, "reply_to")?;
                    let invoker = self.invoker(invocation).ok_or_else(|| {
                        Refusal::invalid("an ephemeral reply answers a recent command invocation")
                    })?;
                    account
                        .send_direct(invoker, text_body)
                        .await
                        .map_err(refused)?;
                    return Ok(json!({"message_id": Value::Null, "ephemeral": true}));
                }
                let dir = self.dir(bot).unwrap_or_default();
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
                let sent = account
                    .send(
                        text(&body, "space")?.to_owned(),
                        text(&body, "channel")?.to_owned(),
                        optional(&body, "thread"),
                        text_body,
                        optional(&body, "reply_to"),
                        files,
                        sticker,
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({"message_id": sent.message_id}))
            }
            "edit_message" => {
                account
                    .edit(
                        text(&body, "space")?.to_owned(),
                        text(&body, "channel")?.to_owned(),
                        text(&body, "message_id")?.to_owned(),
                        text(&body, "text")?.to_owned(),
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({}))
            }
            "delete_message" => {
                account
                    .delete(
                        text(&body, "space")?.to_owned(),
                        text(&body, "channel")?.to_owned(),
                        text(&body, "message_id")?.to_owned(),
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({}))
            }
            "react" | "unreact" => {
                let (space, channel) = (text(&body, "space")?, text(&body, "channel")?);
                let message = self
                    .message_id(space, channel, text(&body, "message_id")?)
                    .await?;
                account
                    .react(
                        space.to_owned(),
                        channel.to_owned(),
                        message,
                        text(&body, "emoji")?.to_owned(),
                        kind == "react",
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({}))
            }
            "create_thread" => {
                let thread = account
                    .create_thread(
                        text(&body, "space")?.to_owned(),
                        text(&body, "channel")?.to_owned(),
                        text(&body, "title")?.to_owned(),
                        optional(&body, "anchor"),
                        body["text"].as_str().unwrap_or_default().to_owned(),
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({"thread": thread}))
            }
            "timeout" => {
                let seconds = body["seconds"]
                    .as_u64()
                    .filter(|s| *s > 0)
                    .ok_or_else(|| Refusal::invalid("seconds is required"))?;
                account
                    .time_out(
                        text(&body, "space")?.to_owned(),
                        text(&body, "account")?.to_owned(),
                        timeout_ms(seconds),
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({"seconds": timeout_ms(seconds) / 1000}))
            }
            "kick" | "ban" => {
                let (space, member) = (
                    text(&body, "space")?.to_owned(),
                    text(&body, "account")?.to_owned(),
                );
                let done = if kind == "kick" {
                    account.kick(space, member).await
                } else {
                    account.ban(space, member).await
                };
                done.map_err(refused)?;
                Ok(json!({}))
            }
            "register_commands" => {
                let commands: Vec<SlashCommand> = serde_json::from_value(body["commands"].clone())
                    .map_err(|e| Refusal::invalid(format!("commands: {e}")))?;
                protocol::validate_commands(&commands).map_err(Refusal::invalid)?;
                // SEAM (lane feat/bot-account-flag): publish the signed command-list record
                // with the bot's member card here, so every client can offer autocomplete.
                let count = commands.len();
                lock(&self.commands).insert(bot.to_owned(), commands);
                Ok(json!({"registered": count}))
            }
            "set_profile" => {
                account
                    .set_profile(
                        optional(&body, "name"),
                        body["about"].as_str().map(str::to_owned),
                    )
                    .await
                    .map_err(refused)?;
                Ok(json!({}))
            }
            "list_members" => {
                let limit = body["limit"]
                    .as_u64()
                    .unwrap_or(100)
                    .clamp(1, MAX_MEMBERS_PAGE);
                let page = account
                    .members_page(
                        text(&body, "space")?.to_owned(),
                        optional(&body, "after"),
                        usize::try_from(limit).unwrap_or(100),
                    )
                    .await
                    .map_err(refused)?;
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
                let around = account
                    .message_around(space.to_owned(), channel.to_owned(), id.to_owned())
                    .await
                    .map_err(refused)?;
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
                let name = account
                    .members_by_id(space.to_owned(), vec![author])
                    .await
                    .ok()
                    .and_then(|m| m["members"][0]["displayName"].as_str().map(str::to_owned))
                    .unwrap_or_default();
                Ok(
                    json!({"message": super::events::message(dto, &name, account.account_id().as_deref())}),
                )
            }
            other => Err(Refusal::invalid(format!("unknown request {other}"))),
        }
    }
}

impl Host for Runtime {
    fn hello(&self, bot: &str) -> BoxFuture<'_, Value> {
        let bot = bot.to_owned();
        Box::pin(async move {
            let filter = lock(&self.bots)
                .get(&bot)
                .map(|r| r.spaces.clone())
                .unwrap_or_default();
            let spaces: Vec<Value> = self
                .account
                .spaces()
                .await
                .ok()
                .and_then(|list| list["spaces"].as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter(|space| {
                    filter.is_empty()
                        || space["spaceId"]
                            .as_str()
                            .is_some_and(|id| filter.contains(id))
                })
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
        bot: &'a str,
        kind: &'a str,
        body: Value,
    ) -> BoxFuture<'a, Result<Value, Refusal>> {
        Box::pin(self.execute(bot, kind, body))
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
