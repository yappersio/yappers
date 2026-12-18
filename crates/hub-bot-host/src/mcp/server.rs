//! The bot's MCP server over the official Rust SDK (`rmcp`): one logical server per bot, over
//! stdio (piped through the daemon's control line by `yappers-server bot mcp stdio`) or
//! streamable HTTP at `/bots/<bot>/mcp` on a loopback listener.
//!
//! HTTP authentication: every request carries `Authorization: Bearer <token>` (never a query
//! string); the token decides the bot, and a missing, wrong or other bot's token is `401` with no
//! reason. A request with an `Origin` header (a browser page: the DNS-rebinding case) is `403`.
use super::engine::{CallError, INSTRUCTIONS, McpEngine, Session};
use axum::{
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
        ToolAnnotations,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    },
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::io::{AsyncRead, AsyncWrite};

/// HTTP sessions one bot holds at once; past it a new session is refused `409`.
pub const MAX_SESSIONS: usize = 8;
/// An HTTP session with no request for this long is closed.
pub const SESSION_IDLE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Where the daemon's HTTP listener binds unless told otherwise.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:8765";

/// The MCP engine of a bot by name, when that bot is open.
pub type Lookup = Arc<dyn Fn(&str) -> Option<Arc<McpEngine>> + Send + Sync>;

/// One MCP session of one bot.
#[derive(Clone)]
pub struct BotMcp {
    engine: Arc<McpEngine>,
    session: Session,
    // The manager may remove a handle before the SDK drops its live handler.
    // Keep the drain outstanding for the lifetime of the handler as well.
    _http_handler: Option<tokio::sync::watch::Receiver<()>>,
}

impl BotMcp {
    #[must_use]
    pub fn new(engine: Arc<McpEngine>, transport: &str) -> Self {
        Self {
            engine,
            session: Session::new(transport),
            _http_handler: None,
        }
    }
}

fn object(value: serde_json::Value) -> Arc<serde_json::Map<String, serde_json::Value>> {
    match value {
        serde_json::Value::Object(map) => Arc::new(map),
        _ => Arc::new(serde_json::Map::new()),
    }
}

impl ServerHandler for BotMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        )
        .with_server_info(Implementation::new(
            format!("yappers-bot-{}", self.engine.host().name()),
            env!("CARGO_PKG_VERSION"),
        ))
        .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let tools = self
            .engine
            .list_tools_for(&self.session)
            .await
            .into_iter()
            .map(|offered| {
                let mut annotations = ToolAnnotations::default();
                annotations.read_only_hint = Some(offered.read_only);
                annotations.destructive_hint = Some(offered.destructive);
                annotations.idempotent_hint = Some(offered.idempotent);
                annotations.open_world_hint = Some(true);
                Tool::new(
                    offered.name,
                    offered.description,
                    object(offered.input_schema),
                )
                .with_annotations(annotations)
            })
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = request
            .arguments
            .map(serde_json::Value::Object)
            .unwrap_or(serde_json::Value::Null);
        let outcome = self
            .engine
            .call_tool(&self.session, &request.name, args)
            .await
            .map_err(|CallError::UnknownTool| {
                McpError::invalid_params(format!("unknown tool {}", request.name), None)
            })?;
        let (value, is_error) = match outcome {
            Ok(value) => (value, false),
            Err(fail) => (fail.body(), true),
        };
        let text = ContentBlock::text(self.session.text_block(&value));
        let mut result = if is_error {
            CallToolResult::error(vec![text])
        } else {
            CallToolResult::success(vec![text])
        };
        result.structured_content = Some(value);
        Ok(result.into())
    }
}

/// Serves one MCP session of `engine` over a byte stream (stdio) until it ends.
pub async fn serve_io<R, W>(engine: Arc<McpEngine>, read: R, write: W, transport: &str)
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    match BotMcp::new(engine, transport).serve((read, write)).await {
        Ok(running) => {
            let _ = running.waiting().await;
        }
        Err(error) => tracing::debug!(%error, "an MCP session did not start"),
    }
}

type HttpService = StreamableHttpService<BotMcp, LocalSessionManager>;

/// One bot's HTTP service: its sessions, and the gate new sessions pass one at a time.
#[derive(Clone)]
struct BotService {
    /// The engine it serves (a reopened bot gets a new service).
    engine: usize,
    credential: Option<super::access::Credential>,
    service: HttpService,
    sessions: Arc<LocalSessionManager>,
    admission: Arc<tokio::sync::Mutex<()>>,
    retired: tokio::sync::watch::Receiver<u64>,
}

#[derive(Clone)]
struct HttpState {
    lookup: Lookup,
    /// The listener is a loopback address: the SDK's own Host check stays on.
    loopback: bool,
    services: Arc<Mutex<HashMap<String, BotService>>>,
}

/// The router: `/bots/<bot>/mcp`, authenticated per request. `loopback` keeps the SDK's
/// Host-header check (localhost names only); a remote listener sits behind a proxy.
pub fn router(lookup: Lookup, loopback: bool) -> axum::Router {
    axum::Router::new()
        .route("/bots/{bot}/mcp", any(handle))
        .with_state(HttpState {
            lookup,
            loopback,
            services: Arc::default(),
        })
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

async fn handle(
    State(state): State<HttpState>,
    Path(bot): Path<String>,
    request: Request<Body>,
) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return (StatusCode::FORBIDDEN, "browser origins are refused").into_response();
    }
    let unauthorized = || {
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "unauthorized",
        )
            .into_response()
    };
    let Some(token) = bearer(request.headers()).map(str::to_owned) else {
        return unauthorized();
    };
    let Some(engine) = (state.lookup)(&bot) else {
        return unauthorized();
    };
    let Some(credential) = engine
        .access()
        .authenticate(&token, crate::events::now_ms())
    else {
        return unauthorized();
    };
    let credential = engine.is_local().then_some(credential);
    let authorized = || {
        engine.access().enabled()
            && credential
                .as_ref()
                .is_none_or(|key| engine.access().is_current(key))
    };
    // A local HTTP session belongs to the key that opened it.
    let key = Arc::as_ptr(&engine) as usize;
    let held = {
        let mut services = state
            .services
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !authorized() {
            return unauthorized();
        }
        match services.get(&bot) {
            Some(held)
                if held.engine == key
                    && held.credential == credential
                    && matches!(held.retired.has_changed(), Ok(false)) =>
            {
                held.clone()
            }
            _ => {
                let factory_engine = Arc::clone(&engine);
                let mut manager = LocalSessionManager::default();
                manager.session_config.keep_alive = Some(SESSION_IDLE);
                let sessions = Arc::new(manager);
                // Subscribe before rechecking access. Stop either observes this
                // manager or prevents it from opening its first session.
                let drained = engine.track_http_manager();
                let mut turned_off = engine.turned_off();
                if !authorized() {
                    return unauthorized();
                }
                let retired = turned_off.clone();
                let admission = Arc::new(tokio::sync::Mutex::new(()));
                let closing_gate = admission.clone();
                let closing = sessions.clone();
                let config = if state.loopback {
                    StreamableHttpServerConfig::default()
                } else {
                    StreamableHttpServerConfig::default().disable_allowed_hosts()
                };
                let cancel = config.cancellation_token.clone();
                tokio::spawn(async move {
                    let _ = turned_off.changed().await;
                    // End the SDK workers and their response streams too.
                    cancel.cancel();
                    let _guard = closing_gate.lock().await;
                    let open: Vec<_> = closing.sessions.write().await.drain().collect();
                    for (_, handle) in open {
                        let _ = handle.close().await;
                    }
                    drop(drained);
                });
                let factory_key = credential.clone();
                let held = BotService {
                    engine: key,
                    credential: credential.clone(),
                    service: StreamableHttpService::new(
                        move || {
                            let mut mcp = BotMcp::new(Arc::clone(&factory_engine), "http");
                            mcp._http_handler = Some(factory_engine.track_http_manager());
                            if let Some(key) = factory_key.clone() {
                                mcp.session = mcp.session.authenticated(key);
                            }
                            Ok(mcp)
                        },
                        Arc::clone(&sessions),
                        config,
                    ),
                    sessions,
                    admission,
                    retired,
                };
                services.insert(bot.clone(), held.clone());
                held
            }
        }
    };
    // A POST without a session id opens a new session: at most MAX_SESSIONS per bot, counted
    // and opened one at a time so two cannot pass the cap together.
    let opens = request.method() == axum::http::Method::POST
        && !request.headers().contains_key("mcp-session-id");
    if !opens {
        return held
            .service
            .handle(request)
            .await
            .map(Body::new)
            .into_response();
    }
    let _admission = held.admission.lock().await;
    let mut retired = held.retired.clone();
    if !authorized() || !matches!(retired.has_changed(), Ok(false)) {
        return unauthorized();
    }
    if held.sessions.sessions.read().await.len() >= MAX_SESSIONS {
        return (
            StatusCode::CONFLICT,
            format!(
                "this bot already has {MAX_SESSIONS} MCP sessions; close one (DELETE) or wait \
                 until one is idle for {} minutes",
                SESSION_IDLE.as_secs() / 60
            ),
        )
            .into_response();
    }
    // A client can stop in the middle of the request body. Cancel its
    // initialization before releasing admission to the drain task.
    tokio::select! {
        biased;
        _ = retired.changed() => unauthorized(),
        response = held.service.handle(request) => response.map(Body::new).into_response(),
    }
}

/// Serves MCP over HTTP on `listener` until the task is dropped.
pub async fn serve_http(listener: tokio::net::TcpListener, lookup: Lookup) {
    let loopback = listener
        .local_addr()
        .is_ok_and(|address| address.ip().is_loopback());
    if let Err(error) = axum::serve(listener, router(lookup, loopback)).await {
        tracing::error!(%error, "the MCP HTTP listener stopped");
    }
}

/// The MCP HTTP listener of one host's bots (yappers-server's daemon, the desktop app's local
/// bots): bound only while at least one bot has MCP on, so a host without AI bots opens no
/// port (review 2026-11-30). The owner of the listener calls [`Self::reconcile`] after anything
/// that may change whether it is wanted.
#[derive(Default)]
pub struct Listener {
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    status: Mutex<ListenerStatus>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ListenerStatus {
    /// No bot has MCP on (or the host turned HTTP off).
    #[default]
    Off,
    Listening(std::net::SocketAddr),
    /// Wanted, but not running: why.
    Down(String),
}

impl Listener {
    /// Binds `address` when `wanted` and none runs (port 0 picks a free one; the answer is
    /// where it listens); stops it when not `wanted` or without an address. A failed bind
    /// leaves the status `Down` with why.
    pub async fn reconcile(
        &self,
        wanted: bool,
        address: Option<std::net::SocketAddr>,
        lookup: impl FnOnce() -> Lookup,
    ) -> Result<Option<std::net::SocketAddr>, String> {
        let mut held = self.task.lock().await;
        let running = held.as_ref().is_some_and(|task| !task.is_finished());
        match (wanted, address) {
            (true, Some(address)) if !running => {
                let listener = match tokio::net::TcpListener::bind(address).await {
                    Ok(listener) => listener,
                    Err(error) => {
                        let error = format!("cannot bind {address}: {error}");
                        self.set_status(ListenerStatus::Down(error.clone()));
                        return Err(error);
                    }
                };
                let bound = listener.local_addr().map_err(|e| e.to_string())?;
                tracing::info!(address = %bound, "MCP over HTTP listening");
                *held = Some(tokio::spawn(serve_http(listener, lookup())));
                self.set_status(ListenerStatus::Listening(bound));
                Ok(Some(bound))
            }
            (true, Some(_)) => Ok(match self.status() {
                ListenerStatus::Listening(bound) => Some(bound),
                _ => None,
            }),
            _ => {
                if let Some(task) = held.take() {
                    task.abort();
                    // The listener is dropped with the task: the port is free once this returns.
                    let _ = task.await;
                    tracing::info!("MCP over HTTP stopped");
                }
                if !matches!(self.status(), ListenerStatus::Down(_)) || !wanted {
                    self.set_status(ListenerStatus::Off);
                }
                Ok(None)
            }
        }
    }

    /// Records why a wanted listener is not running (an address the host refused).
    pub fn set_down(&self, error: String) {
        self.set_status(ListenerStatus::Down(error));
    }

    fn set_status(&self, status: ListenerStatus) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }

    #[must_use]
    pub fn status(&self) -> ListenerStatus {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tests::{public, setup, space};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#;

    /// The status code of one HTTP request to `address`.
    async fn status(address: std::net::SocketAddr, path: &str, headers: &[(&str, &str)]) -> u16 {
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut request = format!(
            "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
            INITIALIZE.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(INITIALIZE);
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut head = [0_u8; 12];
        stream.read_exact(&mut head).await.unwrap();
        std::str::from_utf8(&head[9..12]).unwrap().parse().unwrap()
    }

    #[tokio::test]
    async fn http_refuses_a_missing_wrong_or_foreign_token_and_browser_origins() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, engine, token) = setup(dir.path(), true).await;
        let held = Arc::clone(&engine);
        let lookup: Lookup =
            Arc::new(move |name: &str| (name == "helper").then(|| Arc::clone(&held)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(listener, lookup));
        let auth = format!("Bearer {token}");
        assert_eq!(status(address, "/bots/helper/mcp", &[]).await, 401);
        assert_eq!(
            status(
                address,
                "/bots/helper/mcp",
                &[("Authorization", "Bearer ymcp_wrong")]
            )
            .await,
            401
        );
        assert_eq!(
            status(address, "/bots/other/mcp", &[("Authorization", &auth)]).await,
            401,
            "a token opens only its own bot"
        );
        assert_eq!(
            status(
                address,
                "/bots/helper/mcp",
                &[("Authorization", &auth), ("Origin", "https://evil.example")]
            )
            .await,
            403
        );
        assert_eq!(
            status(address, &format!("/bots/helper/mcp?token={token}"), &[]).await,
            401,
            "never a token in the query string"
        );
        assert_eq!(
            status(address, "/bots/helper/mcp", &[("Authorization", &auth)]).await,
            200
        );
        // At most MAX_SESSIONS sessions per bot: the next initialize is refused.
        for _ in 1..MAX_SESSIONS {
            assert_eq!(
                status(address, "/bots/helper/mcp", &[("Authorization", &auth)]).await,
                200
            );
        }
        assert_eq!(
            status(address, "/bots/helper/mcp", &[("Authorization", &auth)]).await,
            409,
            "past the session cap a new session is refused"
        );
        engine.disable().await.unwrap();
        assert_eq!(
            status(address, "/bots/helper/mcp", &[("Authorization", &auth)]).await,
            401
        );
        server.abort();
    }

    /// One HTTP request: its status and its `mcp-session-id` header, if any.
    async fn exchange(
        address: std::net::SocketAddr,
        body: &str,
        headers: &[(&str, &str)],
    ) -> (u16, Option<String>) {
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut request = format!(
            "POST /bots/helper/mcp HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        request.push_str(body);
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).to_string();
        let status = head[9..12].parse().unwrap();
        let session = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("mcp-session-id")
                .then(|| value.trim().to_owned())
        });
        (status, session)
    }

    /// Review finding 6: turning MCP off ends the bot's open HTTP sessions; a session opened
    /// before is gone even for a client that later holds a new key.
    #[tokio::test]
    async fn turning_mcp_off_closes_every_open_http_session() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, engine, token) = setup(dir.path(), true).await;
        let held = Arc::clone(&engine);
        let lookup: Lookup =
            Arc::new(move |name: &str| (name == "helper").then(|| Arc::clone(&held)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(listener, lookup));
        let auth = format!("Bearer {token}");
        let (status, session) = exchange(address, INITIALIZE, &[("Authorization", &auth)]).await;
        assert_eq!(status, 200);
        let session = session.expect("a session id");
        engine.disable().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let token = engine.enable().await.unwrap();
        let auth = format!("Bearer {token}");
        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let (status, _) = exchange(
            address,
            list,
            &[("Authorization", &auth), ("mcp-session-id", &session)],
        )
        .await;
        assert_eq!(status, 404, "the old session is closed");
        server.abort();
    }

    #[tokio::test]
    async fn fxc_stop_drains_live_and_initializing_sessions_before_persistence() {
        use std::time::Duration;
        use tokio::time::timeout;
        let dir = tempfile::tempdir().unwrap();
        let (_, engine, token) = setup(dir.path(), true).await;
        engine.attach_owner_dms(super::super::tests_local::FakeOwner::new());
        let held = engine.clone();
        let state = HttpState {
            lookup: Arc::new(move |_| Some(held.clone())),
            loopback: true,
            services: Arc::default(),
        };
        let app = axum::Router::new()
            .route("/bots/{bot}/mcp", any(handle))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let auth = format!("Bearer {token}");
        let (code, session) = exchange(address, INITIALIZE, &[("Authorization", &auth)]).await;
        assert_eq!(code, 200);
        assert!(session.is_some());
        let service = state.services.lock().unwrap()["helper"].clone();
        let mut pending = tokio::net::TcpStream::connect(address).await.unwrap();
        let headers = format!(
            "POST /bots/helper/mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            INITIALIZE.len()
        );
        pending.write_all(headers.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(3), async {
            while service.admission.try_lock().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let live = service.sessions.sessions.read().await;
        assert!(!live.is_empty());
        let handle = live.values().next().unwrap().clone();
        let disabling = engine.disable();
        tokio::pin!(disabling);
        assert!(
            timeout(Duration::from_millis(50), &mut disabling)
                .await
                .is_err(),
            "persistence must wait for the session manager"
        );
        assert!(!engine.access().verify(&token, crate::events::now_ms()));
        assert!(super::super::access::Access::open(dir.path()).enabled());
        drop(live);
        timeout(Duration::from_secs(3), disabling)
            .await
            .expect("a stalled body cannot hold Stop")
            .unwrap();
        let _ = pending.write_all(INITIALIZE.as_bytes()).await;
        let mut response = Vec::new();
        timeout(Duration::from_secs(3), pending.read_to_end(&mut response))
            .await
            .unwrap()
            .ok();
        assert!(!response.starts_with(b"HTTP/1.1 200"));
        assert!(service.sessions.sessions.read().await.is_empty());
        assert!(
            handle.establish_common_channel().await.is_err(),
            "the live session worker ended"
        );
        assert!(!super::super::access::Access::open(dir.path()).enabled());
        server.abort();
    }

    #[tokio::test]
    async fn fxc_rotating_a_local_key_rejects_the_old_http_session() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, engine, token) = setup(dir.path(), true).await;
        let owner = super::super::tests_local::FakeOwner::new();
        let original_account = super::super::owner_dms::OwnerDms::owner(&*owner).unwrap();
        engine.attach_owner_dms(owner.clone());
        let held = Arc::clone(&engine);
        let lookup: Lookup =
            Arc::new(move |name: &str| (name == "helper").then(|| Arc::clone(&held)));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(listener, lookup));
        let auth = format!("Bearer {token}");
        let (status, session) = exchange(address, INITIALIZE, &[("Authorization", &auth)]).await;
        assert_eq!(status, 200);
        let session = session.unwrap();

        owner.switch("0b".repeat(32));
        let fresh = format!("Bearer {}", engine.rotate().unwrap());
        owner.switch(original_account);
        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let (status, _) = exchange(
            address,
            list,
            &[("Authorization", &auth), ("mcp-session-id", &session)],
        )
        .await;
        assert_eq!(status, 401);
        let (status, _) = exchange(
            address,
            list,
            &[("Authorization", &fresh), ("mcp-session-id", &session)],
        )
        .await;
        assert_eq!(status, 404);
        let (status, _) = exchange(address, INITIALIZE, &[("Authorization", &fresh)]).await;
        assert_eq!(status, 200);
        server.abort();
    }

    #[tokio::test]
    async fn a_stdio_session_lists_tools_and_labels_member_text() {
        let dir = tempfile::tempdir().unwrap();
        let (_fake, engine, _) = setup(dir.path(), true).await;
        let (client, server) = tokio::io::duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server);
        tokio::spawn(serve_io(engine, server_read, server_write, "stdio"));
        let (client_read, mut client_write) = tokio::io::split(client);
        let mut lines = BufReader::new(client_read).lines();
        let mut send = async |line: String| {
            client_write.write_all(line.as_bytes()).await.unwrap();
            client_write.write_all(b"\n").await.unwrap();
        };
        send(INITIALIZE.to_owned()).await;
        let init: serde_json::Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("untrusted")
        );
        assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], true);
        send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_owned()).await;
        send(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_owned()).await;
        let list: serde_json::Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "read_messages"));
        assert!(!tools.iter().any(|t| t["name"] == "kick_member"));
        let send_tool = tools.iter().find(|t| t["name"] == "send_message").unwrap();
        assert_eq!(send_tool["annotations"]["readOnlyHint"], false);
        assert!(
            send_tool["description"]
                .as_str()
                .unwrap()
                .contains("untrusted")
        );
        send(
            serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                "name":"read_messages","arguments":{"space": space(), "channel": public()}}})
            .to_string(),
        )
        .await;
        let read: serde_json::Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let text = read["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("<untrusted nonce="));
        assert!(
            read["result"]["structuredContent"]["messages"][0]["text"]["untrusted"].is_object()
        );
        send(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#.to_owned()).await;
        let unknown: serde_json::Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert!(
            unknown["error"].is_object(),
            "an unknown tool is a protocol error"
        );
    }
}
