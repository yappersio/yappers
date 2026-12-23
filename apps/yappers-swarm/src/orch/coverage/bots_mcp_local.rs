//! Coverage 94, `bots-mcp-local` (2026-12-13, finding #54): the desktop app's local bot run by
//! an AI agent over MCP, on the real network. A owns the Space and B is a member and A's
//! friend; A's own process hosts the local bot "claude" with its MCP server, as the desktop app
//! does (`bot::local_ai`, over `hub_desktop_lib::local_mcp`), and an MCP client built on the
//! official Rust SDK (`rmcp`) connects to it with the key A's app showed once.
//!
//! - **Key and transport.** A wrong key and a browser `Origin` are refused; a rotated key
//!   ends the old session and needs fresh personal consent. Turning AI off voids every key.
//! - **Defaults off.** Right after connecting the agent sees no Space, no DM tool and no owner
//!   DM tool.
//! - **Space.** With Spaces on and A's Allow AI, `wait_events` shows B's message and the
//!   agent's reply reaches B; B lists the bot with the AI badge.
//! - **send_file.** A file inside the folder A granted reaches B in the channel; a path outside
//!   it is refused.
//! - **Bot DMs.** Off by default; once on, the bot's DM reaches B and B's answer reaches the
//!   agent; switched off, the next call is refused.
//! - **A's DMs.** "Read my private messages" for B shows the agent B's DM to A; "Reply for me"
//!   with "Ask me first" waits until A approves, and B's device shows the DM from A carrying the
//!   signed "sent by claude" mark; "Send directly" sends at once, still marked.
//!
//! Needs `--network public`. The MCP client is the official Rust SDK's (`rmcp`) client side, in
//! this process ([`Client`]). `YAPPERS_MCP_EVIDENCE` names a folder for the run's transcript.

use super::{call, pair, poll, spaces::space_pair_with, yappers_server_samples::wait_press};
use crate::orch::exec::Exec;
use hub_bot_host::ai_consent::ALLOW;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(240);
pub(super) const TIMEOUT: Duration = Duration::from_secs(30 * 60);
const BOT: &str = "claude";

/// The probe's MCP client: the official Rust SDK's client side (`rmcp`), over streamable HTTP,
/// as an agent on this machine connects. Every request and answer is kept for the evidence:
///
/// - `{"op": "connect", "url", "token"}` -> `{"ok", "server", "tools": [names]}`
/// - `{"op": "tools"}` -> `{"tools": [names]}`
/// - `{"op": "call", "name", "args"}` -> `{"isError", "structured", "text"}`
/// - `{"op": "status", "url", "headers"}` -> `{"status"}`: one raw `initialize` POST
/// - `{"op": "close"}`
///
/// A failure answers `{"clientError"}`.
struct Client {
    service: Option<rmcp::service::RunningService<rmcp::RoleClient, ()>>,
    http: reqwest::Client,
    transcript: Vec<Value>,
}

impl Client {
    fn spawn() -> Result<Self, String> {
        // reqwest is built without a TLS provider in this crate; loopback needs none, but the
        // builder wants one installed.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            service: None,
            http,
            transcript: Vec::new(),
        })
    }

    /// One request of the line protocol above, run in this process.
    async fn handle(&mut self, request: &Value) -> Result<Value, String> {
        match request["op"].as_str().unwrap_or_default() {
            "connect" => {
                use rmcp::ServiceExt;
                use rmcp::transport::{
                    StreamableHttpClientTransport,
                    streamable_http_client::StreamableHttpClientTransportConfig,
                };
                if let Some(old) = self.service.take() {
                    let _ = old.cancel().await;
                }
                let config = StreamableHttpClientTransportConfig::with_uri(
                    request["url"].as_str().unwrap_or_default().to_owned(),
                )
                .auth_header(request["token"].as_str().unwrap_or_default().to_owned());
                let transport =
                    StreamableHttpClientTransport::with_client(self.http.clone(), config);
                let service = ().serve(transport).await.map_err(|error| error.to_string())?;
                let server = service
                    .peer_info()
                    .and_then(|info| info.server_info.as_ref().map(|server| json!(server.name)))
                    .unwrap_or(Value::Null);
                let tools = service
                    .list_all_tools()
                    .await
                    .map_err(|error| error.to_string())?;
                self.service = Some(service);
                Ok(json!({"ok": true, "server": server,
                    "tools": tools.iter().map(|tool| tool.name.to_string()).collect::<Vec<_>>()}))
            }
            "tools" => {
                let service = self.service.as_ref().ok_or("not connected")?;
                let tools = service
                    .list_all_tools()
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(
                    json!({"tools": tools.iter().map(|tool| tool.name.to_string()).collect::<Vec<_>>()}),
                )
            }
            "call" => {
                let service = self.service.as_ref().ok_or("not connected")?;
                let arguments = request["args"].as_object().cloned().unwrap_or_default();
                let result = service
                    .call_tool(
                        rmcp::model::CallToolRequestParams::new(
                            request["name"].as_str().unwrap_or_default().to_owned(),
                        )
                        .with_arguments(arguments),
                    )
                    .await
                    .map_err(|error| error.to_string())?;
                let text: Vec<String> = result
                    .content
                    .iter()
                    .filter_map(|block| block.as_text().map(|text| text.text.clone()))
                    .collect();
                Ok(json!({"isError": result.is_error == Some(true),
                    "structured": result.structured_content, "text": text.join("\n")}))
            }
            "status" => {
                let mut post = self
                    .http
                    .post(request["url"].as_str().unwrap_or_default())
                    .header("Content-Type", "application/json")
                    .header("Accept", "application/json, text/event-stream");
                for (name, value) in request["headers"].as_object().into_iter().flatten() {
                    post = post.header(name.as_str(), value.as_str().unwrap_or_default());
                }
                let response = post
                    .body(
                        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                            "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                                "clientInfo": {"name": "status-probe", "version": "1"}}})
                        .to_string(),
                    )
                    .send()
                    .await
                    .map_err(|error| error.to_string())?;
                Ok(json!({"status": response.status().as_u16()}))
            }
            "close" => {
                if let Some(service) = self.service.take() {
                    let _ = service.cancel().await;
                }
                Ok(json!({"ok": true}))
            }
            other => Err(format!("unknown op {other}")),
        }
    }

    async fn send(&mut self, request: Value) -> Result<Value, String> {
        let answer =
            match tokio::time::timeout(Duration::from_secs(60), self.handle(&request)).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(error)) => json!({ "clientError": error }),
                Err(_) => json!({ "clientError": "no answer within 60 s" }),
            };
        // The key never goes into the transcript.
        let mut shown = request.clone();
        if shown.get("token").is_some() {
            shown["token"] = json!("ymcp_<redacted>");
        }
        if let Some(headers) = shown.get_mut("headers").and_then(Value::as_object_mut)
            && headers.contains_key("Authorization")
        {
            headers.insert("Authorization".into(), json!("Bearer <redacted>"));
        }
        let entry = json!({"at_ms": crate::now_ms(), "request": shown, "answer": answer});
        if let Some(dir) = std::env::var_os("YAPPERS_MCP_EVIDENCE") {
            use std::io::Write;
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(PathBuf::from(dir).join("mcp-client.jsonl"))
            {
                let _ = writeln!(file, "{entry}");
            }
        }
        self.transcript.push(entry);
        if let Some(error) = answer.get("clientError") {
            return Err(format!(
                "the MCP client failed {}: {error}",
                entry_request(&self.transcript)
            ));
        }

        Ok(answer)
    }

    async fn connect(&mut self, url: &str, token: &str) -> Result<Vec<String>, String> {
        let answer = self
            .send(json!({"op": "connect", "url": url, "token": token}))
            .await?;
        Ok(names(&answer["tools"]))
    }

    async fn tools(&mut self) -> Result<Vec<String>, String> {
        Ok(names(&self.send(json!({"op": "tools"})).await?["tools"]))
    }

    /// One tool call: the structured result, or the refusal's code. A `rate_limited` answer is
    /// waited out and the call made again, as an agent does.
    async fn call(&mut self, name: &str, args: Value) -> Result<Result<Value, String>, String> {
        for _ in 0..8 {
            let answer = self
                .send(json!({"op": "call", "name": name, "args": args}))
                .await?;
            let structured = answer["structured"].clone();
            if answer["isError"] != true {
                return Ok(Ok(structured));
            }
            let code = structured["code"].as_str().unwrap_or("error").to_owned();
            if code != "rate_limited" {
                return Ok(Err(code));
            }
            let wait = structured["retry_after_ms"].as_u64().unwrap_or(3_000);
            tokio::time::sleep(Duration::from_millis(wait.clamp(100, 60_000) + 100)).await;
        }
        Ok(Err("rate_limited".to_owned()))
    }

    async fn status(&mut self, url: &str, headers: Value) -> Result<u64, String> {
        let answer = self
            .send(json!({"op": "status", "url": url, "headers": headers}))
            .await?;
        answer["status"]
            .as_u64()
            .ok_or_else(|| "no status".to_owned())
    }

    async fn close(mut self) -> Vec<Value> {
        let _ = self.send(json!({"op": "close"})).await;
        self.transcript
    }
}

/// The newest request of a transcript, as kept (no key).
fn entry_request(transcript: &[Value]) -> String {
    transcript
        .last()
        .map(|entry| entry["request"].to_string())
        .unwrap_or_default()
}

fn names(tools: &Value) -> Vec<String> {
    tools
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool.as_str().map(str::to_owned))
        .collect()
}

fn untrusted_text(value: &Value) -> &str {
    value["untrusted"]["text"].as_str().unwrap_or_default()
}

/// The run's evidence: steps with what each saw.
struct Evidence {
    dir: Option<PathBuf>,
    steps: Vec<Value>,
}

impl Evidence {
    fn step(&mut self, name: &str, detail: Value) {
        tracing::info!(step = name, "bots-mcp-local");
        self.steps
            .push(json!({"at_ms": crate::now_ms(), "step": name, "detail": detail}));
    }

    fn save(&self, transcripts: &[Vec<Value>]) {
        let Some(dir) = &self.dir else { return };
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(
            dir.join("steps.json"),
            serde_json::to_vec_pretty(&self.steps).unwrap_or_default(),
        );
        for (index, transcript) in transcripts.iter().enumerate() {
            let _ = std::fs::write(
                dir.join(format!("mcp-client-{index}.json")),
                serde_json::to_vec_pretty(transcript).unwrap_or_default(),
            );
        }
    }
}

/// `device`'s DM page with `peer` until a message holds `nonce`: that message, as the app
/// shows it.
async fn dm_until(exec: &Exec, device: &str, peer: &str, nonce: &str) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        let page = call(exec, device, "dm_page", json!({"peer": peer})).await?;
        if let Some(found) = page["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(nonce))
            })
        {
            return Ok(found.clone());
        }
        if Instant::now() > deadline {
            return Err(format!("{device} never showed the DM {nonce} from {peer}"));
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

/// Whether a `contacts` answer lists `account` as an accepted friend.
fn accepted(contacts: &Value, account: &str) -> bool {
    fn walk(value: &Value, account: &str) -> bool {
        match value {
            Value::Object(map) => {
                (map.get("accountId").and_then(Value::as_str) == Some(account)
                    && map.get("state").and_then(Value::as_str) == Some("accepted"))
                    || map.values().any(|value| walk(value, account))
            }
            Value::Array(items) => items.iter().any(|value| walk(value, account)),
            _ => false,
        }
    }
    walk(contacts, account)
}

/// What A's "What this bot may do" page holds, sent whole as the page does.
struct Page {
    grants: Value,
    folders: Vec<String>,
    mentions_only: bool,
    reply_ask_first: bool,
    yapp_ask_first: bool,
}

impl Page {
    /// A local bot's first page: everything off, woken by its owner only.
    fn new() -> Self {
        Self {
            grants: json!({"wake": {"include": [{"kind": "owner"}]}}),
            folders: Vec::new(),
            mentions_only: true,
            reply_ask_first: true,
            yapp_ask_first: true,
        }
    }

    fn include(&mut self, perm: &str, target: Value) {
        let list = &mut self.grants[perm]["include"];
        if !list.is_array() {
            *list = json!([]);
        }
        if let Some(list) = list.as_array_mut()
            && !list.contains(&target)
        {
            list.push(target);
        }
    }

    fn remove(&mut self, perm: &str, target: &Value) {
        if let Some(list) = self.grants[perm]["include"].as_array_mut() {
            list.retain(|item| item != target);
        }
    }

    fn switches(&self) -> Value {
        json!({"grants": self.grants, "wakeMentionsOnly": self.mentions_only, "historyDays": 7,
            "allChannels": false, "approvalDestructive": true, "fileFolders": self.folders,
            "createYappAskFirst": self.yapp_ask_first})
    }

    fn personal(&self, status: &Value, peer: &str) -> Value {
        let dm = json!({"include":[{"kind":"dm", "account":peer}], "exclude":[]});
        let mut switches = self.switches();
        switches["ownerUpdate"] = json!({
            "account":status["account"], "tokenCreatedAtMs":status["tokenCreatedAtMs"],
            "policy":{"read":dm, "reply":dm, "historyDays":7,
                      "replyAskFirst":self.reply_ask_first, "myYapps":false}
        });
        switches
    }
}

#[test]
fn fxc_probe_switches_match_desktop_settings() {
    let page = Page::new();
    let update = page.switches();
    assert!(update.get("ownerUpdate").is_none());
    serde_json::from_value::<hub_desktop_lib::local_mcp::McpSwitches>(update).unwrap();
    let account = "ab".repeat(32);
    let peer = "cd".repeat(32);
    let status = json!({"account":account, "tokenCreatedAtMs":123});
    let personal = page.personal(&status, &peer);
    assert_eq!(personal["ownerUpdate"]["account"], account);
    assert_eq!(personal["ownerUpdate"]["tokenCreatedAtMs"], 123);
    assert!(personal["grants"].get("owner_read").is_none());
    serde_json::from_value::<hub_desktop_lib::local_mcp::McpSwitches>(personal).unwrap();
}

/// A `send_space` mention of `account` at the start of `text` (`@name ...`): its reference.
fn mention(text: &str, account: &str) -> Value {
    let end = text.find(' ').unwrap_or(text.len());
    json!([{"start": 0, "end": text[..end].encode_utf16().count(), "kind": "member", "id": account}])
}

/// An event that holds a nonce, and every event delivered with it.
struct Woken {
    event: Value,
    seen: Vec<Value>,
}

impl Woken {
    fn woke_also(&self, nonce: &str) -> bool {
        self.seen
            .iter()
            .any(|event| event.to_string().contains(nonce))
    }
}

/// Calls `wait_events` until an event holds `nonce` (`Some`) or `within` passes (`None`).
async fn wait_for(
    client: &mut Client,
    cursor: &mut String,
    nonce: &str,
    within: Duration,
) -> Result<Option<Woken>, String> {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
            .clamp(1, 20);
        let page = client
            .call(
                "wait_events",
                json!({"cursor": cursor.clone(), "timeout_s": left}),
            )
            .await?
            .map_err(|code| format!("wait_events refused: {code}"))?;
        if let Some(next) = page["cursor"].as_str() {
            *cursor = next.to_owned();
        }
        for event in page["events"].as_array().into_iter().flatten() {
            seen.push(event.clone());
            if event.to_string().contains(nonce) {
                return Ok(Some(Woken {
                    event: event.clone(),
                    seen,
                }));
            }
        }
    }
    Ok(None)
}

/// `search_messages` in `space` until a message holds `nonce`.
async fn search_until(client: &mut Client, space: &str, nonce: &str) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        let found = client
            .call("search_messages", json!({"space": space, "text": nonce}))
            .await?
            .map_err(|code| format!("search_messages refused: {code}"))?;
        if let Some(hit) = found["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|message| message.to_string().contains(nonce))
        {
            return Ok(hit.clone());
        }
        if Instant::now() > deadline {
            return Err(format!("search_messages never found {nonce}"));
        }
        tokio::time::sleep(Duration::from_millis(1_000)).await;
    }
}

/// Reads the DM with `account` through `tool` until a message holds `marker`.
async fn read_until(
    client: &mut Client,
    tool: &str,
    account: &str,
    marker: &str,
) -> Result<Value, String> {
    let deadline = Instant::now() + WAIT;
    loop {
        let page = client
            .call(tool, json!({"account": account}))
            .await?
            .map_err(|code| format!("{tool} refused: {code}"))?;
        if let Some(found) = page["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|message| untrusted_text(&message["text"]).contains(marker))
        {
            return Ok(found.clone());
        }
        if Instant::now() > deadline {
            return Err(format!("{tool} never showed {marker}"));
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let mut evidence = Evidence {
        dir: std::env::var_os("YAPPERS_MCP_EVIDENCE").map(PathBuf::from),
        steps: Vec::new(),
    };
    let mut transcripts = Vec::new();
    let result = probe(exec, &mut evidence, &mut transcripts).await;
    evidence.step(
        "result",
        json!({"ok": result.is_ok(), "error": result.as_ref().err()}),
    );
    evidence.save(&transcripts);
    result
}

#[allow(clippy::too_many_lines)]
async fn probe(
    exec: &Exec,
    evidence: &mut Evidence,
    transcripts: &mut Vec<Vec<Value>>,
) -> Result<(), String> {
    let (owner, member, owner_id, member_id) = pair(exec)?;
    let (space, channel) = space_pair_with(
        exec,
        &owner,
        &member,
        &member_id,
        json!({"name": "bots-mcp-local", "joinPolicy": "open"}),
    )
    .await?;
    let space = space.as_str().ok_or("space id")?.to_owned();
    let channel = channel.as_str().ok_or("channel id")?.to_owned();
    let (a, b) = (owner.devices[0].clone(), member.devices[0].clone());
    let named = |extra: Value| {
        let mut args = json!({"name": BOT});
        if let (Some(args), Value::Object(extra)) = (args.as_object_mut(), extra) {
            args.extend(extra);
        }
        args
    };
    let mut page = Page::new();
    let all_spaces = json!({"kind": "all_spaces"});
    let all_dms = json!({"kind": "all_dms"});

    // A creates the local bot "claude"; it joins the Space; A and B befriend it.
    let opened = call(exec, &a, "local_ai_open", named(json!({}))).await?;
    let bot_id = opened["account"].as_str().ok_or("bot account")?.to_owned();
    let link = call(
        exec,
        &a,
        "join_link",
        json!({"spaceId": space, "requiresApproval": false, "maxUses": 1}),
    )
    .await?;
    call(
        exec,
        &a,
        "local_ai_join",
        named(json!({"invite": link["linkText"]})),
    )
    .await?;
    let invite = call(exec, &a, "local_ai_friend_invite", named(json!({}))).await?;
    for (device, name) in [(&a, "Ada"), (&b, "Serhan")] {
        call(
            exec,
            device,
            "request_friend",
            json!({"kind": "invite", "code": invite["invite"], "displayName": name,
                "expectedAccountId": bot_id}),
        )
        .await?;
    }
    let deadline = Instant::now() + WAIT;
    loop {
        call(exec, &a, "local_ai_friend_accept", named(json!({}))).await?;
        let theirs = call(exec, &b, "contacts", json!({})).await?;
        let mine = call(exec, &a, "contacts", json!({})).await?;
        if accepted(&theirs, &bot_id) && accepted(&mine, &bot_id) {
            break;
        }
        if Instant::now() > deadline {
            return Err("the bot never became A's and B's friend".into());
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    evidence.step(
        "bot created, in the Space, friends with A and B",
        json!({"bot": bot_id, "space": space}),
    );

    // "Connect an AI agent": the key, once.
    let enabled = call(exec, &a, "local_ai_enable", named(json!({}))).await?;
    let token = enabled["token"].as_str().ok_or("token")?.to_owned();
    let url = enabled["url"].as_str().ok_or("url")?.to_owned();
    if !token.starts_with("ymcp_") || !url.starts_with("http://127.0.0.1:") {
        return Err(format!("unexpected key or url: {url}"));
    }
    let shown_again = call(exec, &a, "local_ai_status", named(json!({}))).await?;
    if shown_again["account"] != owner_id || !shown_again["tokenCreatedAtMs"].is_u64() {
        return Err("the agent key is missing its owner or generation".into());
    }
    if shown_again.to_string().contains(&token) {
        return Err("the status shows the key again".into());
    }
    evidence.step(
        "MCP on: key shown once, listener on loopback",
        json!({"url": url, "status": shown_again}),
    );

    let mut client = Client::spawn()?;
    let bearer = format!("Bearer {token}");
    let refused_wrong = client
        .status(&url, json!({"Authorization": "Bearer ymcp_wrong"}))
        .await?;
    let refused_none = client.status(&url, json!({})).await?;
    let refused_origin = client
        .status(
            &url,
            json!({"Authorization": bearer, "Origin": "https://evil.example"}),
        )
        .await?;
    let accepted = client
        .status(&url, json!({"Authorization": bearer}))
        .await?;
    evidence.step(
        "wrong key, no key and a browser Origin refused",
        json!({"wrong_key": refused_wrong, "no_key": refused_none, "origin": refused_origin,
            "right_key": accepted}),
    );
    if (refused_wrong, refused_none, refused_origin, accepted) != (401, 401, 403, 200) {
        return Err("the transport checks answered other codes".into());
    }

    // Everything is off until A turns it on.
    let tools = client.connect(&url, &token).await?;
    for hidden in [
        "read_messages",
        "send_dm",
        "read_user_dm",
        "send_user_dm",
        "send_file",
    ] {
        if tools.iter().any(|tool| tool == hidden) {
            return Err(format!("{hidden} is offered before A allowed it"));
        }
    }
    let whoami = client.call("whoami", json!({})).await?;
    evidence.step(
        "connected: only whoami/list_spaces before any switch",
        json!({"tools": tools, "whoami": whoami}),
    );

    // Spaces on, and A presses Allow AI.
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            for perm in ["read", "send", "send_file"] {
                page.include(perm, all_spaces.clone());
            }
            page.switches()
        })})),
    )
    .await?;
    let asked = call(
        exec,
        &a,
        "local_ai_ask_consent",
        named(json!({"space": space, "channel": channel})),
    )
    .await?;
    let card = asked["card"].as_str().ok_or("consent card")?.to_owned();
    wait_press(exec, &a, &space, &channel, &card, ALLOW).await?;
    let deadline = Instant::now() + WAIT;
    while call(exec, &a, "local_ai_consent", named(json!({"space": space}))).await?["allowed"]
        != true
    {
        if Instant::now() > deadline {
            return Err("Allow AI never took effect".into());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let members = poll(exec, &b, "members", json!({"spaceId": space}), |members| {
        members["members"].as_array().is_some_and(|rows| {
            rows.iter().any(|row| {
                row["accountId"] == bot_id.as_str()
                    && row["automated"] == true
                    && row["aiOperated"] == true
            })
        })
    })
    .await
    .map_err(|error| format!("B does not show the bot's AI badge: {error}"))?;
    evidence.step(
        "Spaces on, Allow AI pressed; B lists the bot with BOT and AI",
        json!({"bot_row": members["members"].as_array().and_then(|rows| rows.iter().find(|r| r["accountId"] == bot_id.as_str()))}),
    );

    // Who may wake the agent: by default only A. B's mention stays quiet, though the agent can
    // read it; once A whitelists B, B's plain message still does not wake it, B's mention does.
    let first = client
        .call("wait_events", json!({"timeout_s": 1}))
        .await?
        .map_err(|code| format!("wait_events refused: {code}"))?;
    let mut cursor = first["cursor"].as_str().unwrap_or("0").to_owned();
    let say = |nonce_key: &str, text: &str, mentioned: bool| {
        let nonce = crate::nonce::item_nonce(exec.config.seed, nonce_key);
        let text = format!("{text} {}", crate::nonce::item_marker(&nonce));
        let mut args = json!({"spaceId": space, "channelId": channel, "text": text});
        if mentioned {
            args["references"] = mention(&text, &bot_id);
        }
        (nonce, args)
    };
    let (noise, noise_args) = say("cov94-noise", "@claude are you there?", true);
    call(exec, &b, "send_space", noise_args).await?;
    let quiet = wait_for(&mut client, &mut cursor, &noise, Duration::from_secs(25)).await?;
    if quiet.is_some() {
        return Err("B's mention woke the agent before A whitelisted B".into());
    }
    let read_noise = search_until(&mut client, &space, &noise).await?;
    evidence.step(
        "wake whitelist: by default B's @mention does not wake the agent, which can still search it",
        json!({"woken": false, "search_found": read_noise}),
    );
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            page.include("wake", json!({"kind": "person", "account": member_id}));
            page.switches()
        })})),
    )
    .await?;
    let (plain, plain_args) = say("cov94-plain", "lunch is at noon", false);
    call(exec, &b, "send_space", plain_args).await?;
    let (asking, asking_args) = say("cov94-ask", "@claude what time is the meetup?", true);
    tokio::time::sleep(Duration::from_secs(2)).await;
    call(exec, &b, "send_space", asking_args).await?;
    let event = wait_for(&mut client, &mut cursor, &asking, WAIT)
        .await?
        .ok_or("B's mention never woke the agent after A whitelisted B")?;
    if event.woke_also(&plain) {
        return Err("B's plain message woke the agent".into());
    }
    let event = event.event;
    let asked_id = event["message"]["id"]
        .as_str()
        .or_else(|| event["message_id"].as_str())
        .ok_or_else(|| format!("no message id in the event {event}"))?
        .to_owned();
    let around = client
        .call(
            "read_messages",
            json!({"space": space, "channel": channel, "around": asked_id}),
        )
        .await?
        .map_err(|code| format!("read_messages around refused: {code}"))?;
    if !around.to_string().contains(&plain) {
        return Err("reading around B's mention did not show B's earlier message".into());
    }
    let answer_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-reply");
    let reply = client
        .call(
            "reply",
            json!({"space": space, "channel": channel, "message_id": asked_id,
                "text": format!("At seven. {}", crate::nonce::item_marker(&answer_nonce))}),
        )
        .await?
        .map_err(|code| format!("reply refused: {code}"))?;
    let seen = poll(
        exec,
        &b,
        "space_find",
        json!({"spaceId": space, "channelId": channel, "nonce": answer_nonce}),
        |_| true,
    )
    .await
    .map_err(|error| format!("B never saw the agent's reply: {error}"))?;
    evidence.step(
        "whitelisted B: the plain message stayed quiet, the mention woke the agent; reading around it showed the plain one; the reply reached B",
        json!({"event": event, "around_count": around["messages"].as_array().map(Vec::len),
            "reply": reply, "b_sees": seen}),
    );

    // send_file: only inside the folder A granted.
    let share = std::env::temp_dir().join(format!("cov94-share-{}", crate::now_ms()));
    std::fs::create_dir_all(&share).map_err(|error| error.to_string())?;
    let share = share.canonicalize().map_err(|error| error.to_string())?;
    let file = share.join("agenda.txt");
    std::fs::write(&file, b"1. intro\n2. demo\n").map_err(|error| error.to_string())?;
    let outside = share
        .parent()
        .ok_or("missing temp directory")?
        .join(format!("cov94-outside-{}.txt", crate::now_ms()));
    std::fs::write(&outside, b"not for the agent").map_err(|error| error.to_string())?;
    let before_folder = client
        .call(
            "send_file",
            json!({"space": space, "channel": channel, "path": file.to_string_lossy()}),
        )
        .await?;
    let granted = call(
        exec,
        &a,
        "local_ai_folder",
        named(json!({"folder": share.to_string_lossy()})),
    )
    .await?;
    if granted["added"] != true {
        return Err("the native folder grant failed".into());
    }
    let granted = call(exec, &a, "local_ai_status", named(json!({}))).await?;
    page.folders = granted["settings"]["file_folders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|folder| folder.as_str().map(str::to_owned))
        .collect();
    let file_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-file");
    let sent_file = client
        .call(
            "send_file",
            json!({"space": space, "channel": channel, "path": file.to_string_lossy(),
                "text": format!("the agenda {}", crate::nonce::item_marker(&file_nonce))}),
        )
        .await?
        .map_err(|code| format!("send_file refused: {code}"))?;
    let outside_try = client
        .call(
            "send_file",
            json!({"space": space, "channel": channel, "path": outside.to_string_lossy()}),
        )
        .await?;
    let b_file = poll(
        exec,
        &b,
        "space_find",
        json!({"spaceId": space, "channelId": channel, "nonce": file_nonce}),
        |_| true,
    )
    .await
    .map_err(|error| format!("B never saw the agent's file: {error}"))?;
    evidence.step(
        "send_file: refused before a folder, sent from the granted folder, refused outside",
        json!({"before_folder": before_folder, "sent": sent_file, "outside": outside_try,
            "b_sees": b_file}),
    );
    if before_folder.is_ok() || outside_try.is_ok() {
        return Err("send_file took a path outside the granted folder".into());
    }

    // Bot DMs: off, then on, then off.
    let off = client
        .call("send_dm", json!({"account": member_id, "text": "hi"}))
        .await?;
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            for perm in ["read", "send", "send_file"] {
                page.include(perm, all_dms.clone());
            }
            page.switches()
        })})),
    )
    .await?;
    let dm_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-bot-dm");
    let sent_dm = client
        .call(
            "send_dm",
            json!({"account": member_id,
                "text": format!("Hello from the bot {}", crate::nonce::item_marker(&dm_nonce))}),
        )
        .await?
        .map_err(|code| format!("send_dm refused: {code}"))?;
    let b_dm = poll(
        exec,
        &b,
        "dm_find",
        json!({"peer": bot_id, "nonce": dm_nonce}),
        |_| true,
    )
    .await
    .map_err(|error| format!("B never got the bot's DM: {error}"))?;
    let back = crate::nonce::item_nonce(exec.config.seed, "cov94-bot-dm-back");
    let back_marker = crate::nonce::item_marker(&back);
    call(
        exec,
        &b,
        "send_dm",
        json!({"peer": bot_id, "text": format!("thanks bot {back_marker}")}),
    )
    .await?;
    let read_back = read_until(&mut client, "read_dm", &member_id, &back_marker).await?;
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            for perm in ["read", "send", "send_file"] {
                page.remove(perm, &all_dms);
            }
            page.switches()
        })})),
    )
    .await?;
    let switched_off = client
        .call(
            "send_dm",
            json!({"account": member_id, "text": "still here?"}),
        )
        .await?;
    evidence.step(
        "bot DMs: refused while off, DM reached B, B's answer read, refused once off again",
        json!({"off": off, "sent": sent_dm, "b_sees": b_dm, "read_back": read_back,
            "switched_off": switched_off}),
    );
    if off.is_ok() || switched_off.is_ok() {
        return Err("the bot's DMs worked while the switch was off".into());
    }

    // A's own DMs: read B's, then reply for A, asking first.
    let private = crate::nonce::item_nonce(exec.config.seed, "cov94-private");
    let private_marker = crate::nonce::item_marker(&private);
    call(
        exec,
        &b,
        "send_dm",
        json!({"peer": owner_id, "text": format!("are you coming tonight? {private_marker}")}),
    )
    .await?;
    let not_granted = client
        .call("read_user_dm", json!({"account": member_id}))
        .await?;
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": page.personal(&shown_again, &member_id)})),
    )
    .await?;
    let tools_now = client.tools().await?;
    let read_private = read_until(&mut client, "read_user_dm", &member_id, &private_marker).await?;
    let reply_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-for-a");
    let held = client
        .call(
            "send_user_dm",
            json!({"account": member_id,
                "text": format!("Yes, see you at seven! {}", crate::nonce::item_marker(&reply_nonce))}),
        )
        .await?
        .map_err(|code| format!("send_user_dm refused: {code}"))?;
    if held["status"] != "pending_approval" {
        return Err(format!("a reply for A went without asking: {held}"));
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    if call(
        exec,
        &b,
        "dm_find",
        json!({"peer": owner_id, "nonce": reply_nonce}),
    )
    .await
    .is_ok()
    {
        return Err("B got the reply before A approved it".into());
    }
    let waiting = call(exec, &a, "local_ai_status", named(json!({}))).await?;
    let approval = waiting["approvals"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["tool"] == "send_user_dm"))
        .ok_or("A's app lists no waiting reply")?
        .clone();
    let decided = call(
        exec,
        &a,
        "local_ai_decide",
        named(json!({"id": approval["approval_id"], "approve": true})),
    )
    .await?;
    let status_after = client
        .call(
            "approval_status",
            json!({"approval_id": held["approval_id"]}),
        )
        .await?;
    let b_marked = dm_until(exec, &b, &owner_id, &reply_nonce).await?;
    if b_marked["aiSentBy"]["botName"]
        .as_str()
        .is_none_or(str::is_empty)
        || b_marked["aiSentBy"]["bot"] != bot_id.as_str()
        || b_marked["direction"] != "incoming"
    {
        return Err(format!(
            "B's view of A's reply lacks the AI mark: {b_marked}"
        ));
    }
    evidence.step(
        "A's DMs: refused before the grant; B's DM to A read; reply waited for A's approval; B sees it from A with the signed AI mark",
        json!({"not_granted": not_granted, "tools": tools_now, "read": read_private,
            "held": held, "a_sees_waiting": approval, "decided": decided,
            "approval_status": status_after, "b_sees": b_marked}),
    );
    if not_granted.is_ok() {
        return Err("read_user_dm worked before A granted it".into());
    }

    // "Send directly": no wait, still marked.
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            page.reply_ask_first = false;
            page.personal(&waiting, &member_id)
        })})),
    )
    .await?;
    let direct_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-direct");
    let direct = client
        .call(
            "send_user_dm",
            json!({"account": member_id,
                "text": format!("Bringing snacks. {}", crate::nonce::item_marker(&direct_nonce))}),
        )
        .await?
        .map_err(|code| format!("send_user_dm refused: {code}"))?;
    let b_direct = dm_until(exec, &b, &owner_id, &direct_nonce).await?;
    if b_direct["aiSentBy"]["bot"] != bot_id.as_str() {
        return Err(format!("the direct reply lacks the AI mark: {b_direct}"));
    }
    evidence.step(
        "send directly: sent at once, still marked on B",
        json!({"sent": direct, "b_sees": b_direct}),
    );

    // The owner's use case: A DMs the bot "make me a Yapp ... and send it to the chat"; the
    // agent hears it (A may wake it, and A's DM is readable as the owner's), makes the Yapp,
    // A approves it, and it opens on B's device.
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches": ({
            page.include("read", json!({"kind": "owner"}));
            page.include("create_yapp", json!({"kind": "channel", "space": space, "channel": channel}));
            page.switches()
        })})),
    )
    .await?;
    // The agent looks at the bot's DMs once (as an agent's loop does) before A writes.
    let _ = wait_for(&mut client, &mut cursor, "-", Duration::from_secs(3)).await?;
    let request = crate::nonce::item_nonce(exec.config.seed, "cov94-yapp-ask");
    call(
        exec,
        &a,
        "send_dm",
        json!({"peer": bot_id, "text": format!(
            "make me a Yapp that rolls a die and send it to the chat {}",
            crate::nonce::item_marker(&request)
        )}),
    )
    .await?;
    let asked_dm = wait_for(&mut client, &mut cursor, &request, WAIT)
        .await?
        .ok_or("A's DM to the bot never woke the agent")?
        .event;
    let yapp_nonce = crate::nonce::item_nonce(exec.config.seed, "cov94-yapp");
    let made = client
        .call(
            "create_yapp",
            json!({"name": format!("Dice {yapp_nonce}"), "description": "Roll a die",
                "space": space, "channel": channel,
                "files": {
                    "index.html": "<!doctype html><meta charset=\"utf-8\"><title>Dice</title><link rel=\"stylesheet\" href=\"style.css\"><button id=\"roll\">Roll</button><p id=\"out\">?</p><script src=\"app.js\"></script>",
                    "app.js": "document.getElementById('roll').onclick = () => { document.getElementById('out').textContent = 1 + Math.floor(Math.random() * 6); };",
                    "style.css": "body { font-family: sans-serif; text-align: center; } #out { font-size: 3em; }",
                }}),
        )
        .await?
        .map_err(|code| format!("create_yapp refused: {code}"))?;
    if made["status"] != "pending_approval" {
        return Err(format!("create_yapp did not ask A first: {made}"));
    }
    let waiting = call(exec, &a, "local_ai_status", named(json!({}))).await?;
    let approval = waiting["approvals"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["tool"] == "create_yapp"))
        .ok_or("A's app lists no waiting Yapp")?
        .clone();
    let decided = call(
        exec,
        &a,
        "local_ai_decide",
        named(json!({"id": approval["approval_id"], "approve": true})),
    )
    .await?;
    let message_id = decided["result"]["message_id"]
        .as_str()
        .ok_or_else(|| format!("the approved Yapp was not posted: {decided}"))?
        .to_owned();
    poll(
        exec,
        &b,
        "webxdc_fetch_channel_bundle",
        json!({"spaceId": space, "channelId": channel, "operationId": message_id}),
        |fetched| fetched["fetched"] == true,
    )
    .await
    .map_err(|error| format!("B never fetched the agent's Yapp: {error}"))?;
    let opened = poll(
        exec,
        &b,
        "webxdc_open_probe",
        json!({"spaceId": space, "channelId": channel, "operationId": message_id}),
        |opened| opened["ok"] == true,
    )
    .await
    .map_err(|error| format!("the agent's Yapp never opened on B: {error}"))?;
    if opened["bundleHash"] != decided["result"]["bundle_hash"] {
        return Err(format!("B opened another bundle: {opened} vs {decided}"));
    }
    let offline = client
        .call(
            "create_yapp",
            json!({"name": "Tracker", "space": space, "channel": channel,
                "files": {"index.html": "<script src=\"https://cdn.example/x.js\"></script>"}}),
        )
        .await?;
    evidence.step(
        "owner's DM woke the agent; create_yapp passed the import check, waited for A's approval, was posted and opened on B; a Yapp reaching the network was refused",
        json!({"dm_event": asked_dm, "pending": made, "a_sees_waiting": approval,
            "decided": decided, "b_opened": opened, "network_yapp": offline}),
    );
    if offline.is_ok() {
        return Err("a Yapp that loads from the network was accepted".into());
    }

    // Rotate, then turn off.
    let rotated = call(exec, &a, "local_ai_rotate", named(json!({}))).await?;
    let new_token = rotated["token"].as_str().ok_or("new token")?.to_owned();
    let old_status = client
        .status(&url, json!({"Authorization": bearer}))
        .await?;
    let new_works = client
        .status(
            &url,
            json!({"Authorization": format!("Bearer {new_token}")}),
        )
        .await?;
    transcripts.push(
        std::mem::replace(&mut client, Client::spawn()?)
            .close()
            .await,
    );
    let tools_new = client.connect(&url, &new_token).await?;
    let denied = client
        .call("read_user_dm", json!({"account":member_id}))
        .await?;
    if tools_new
        .iter()
        .any(|tool| tool == "read_user_dm" || tool == "send_user_dm")
        || denied.is_ok()
    {
        return Err("the new key inherited personal access".into());
    }
    let fresh = call(exec, &a, "local_ai_status", named(json!({}))).await?;
    page.reply_ask_first = true;
    call(
        exec,
        &a,
        "local_ai_set",
        named(json!({"switches":page.personal(&fresh, &member_id)})),
    )
    .await?;
    read_until(&mut client, "read_user_dm", &member_id, &private_marker).await?;
    call(exec, &a, "local_ai_disable", named(json!({}))).await?;
    let after_off = client
        .status(
            &url,
            json!({"Authorization": format!("Bearer {new_token}")}),
        )
        .await;
    let after_off_call = client.call("whoami", json!({})).await;
    let audit = call(exec, &a, "local_ai_audit", named(json!({"lines": 200}))).await?;
    evidence.step(
        "Rotation revoked the old key and required fresh personal consent",
        json!({"old_status": old_status, "new_key": new_works, "tools_new": tools_new.len(),
            "after_off_status": after_off.as_ref().map_err(String::clone),
            "after_off_call": format!("{after_off_call:?}"), "audit": audit["entries"]}),
    );
    transcripts.push(client.close().await);
    if (old_status, new_works) != (401, 200) {
        return Err("rotation failed to replace the desktop key immediately".into());
    }
    if audit["entries"].as_array().is_none_or(|entries| {
        entries.is_empty()
            || entries.iter().any(|entry| {
                !entry["timeMs"].is_number()
                    || !entry["what"].is_string()
                    || !entry["result"].is_string()
                    || entry.as_object().is_none_or(|row| row.len() != 3)
            })
    }) {
        return Err("expected structured activity without message content".into());
    }
    match after_off {
        // The listener closed with the last bot: nothing answers.
        Err(_) => {}
        Ok(401) => {}
        Ok(code) => return Err(format!("a key worked after Turn off AI: {code}")),
    }
    let _ = std::fs::remove_dir_all(&share);
    let _ = std::fs::remove_file(&outside);
    Ok(())
}
