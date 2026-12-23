//! One dedicated-host listener and optional fixed R5 worker over the current service.
//! The shared endpoint factory owns routing/privacy; custody commits never await
//! provider I/O. Shutdown closes admission and retains ownership with live jobs.
//! The same listener serves the link preview protocol unless it is turned off.

use axum::response::IntoResponse;

use super::{HostError, HostIdentity, LEDGER_FILE, MESSAGE_FILE};
use crate::{
    PushGateway, Service, ServiceConfigError, ServiceStartError,
    mailbox::{PushAdapterError, PushDispatchTurn},
};
use hub_core::link_preview::{LinkPreviewRequest, LinkPreviewResponse};
use hub_link_preview::{FetchError, PreviewConfig, PreviewService, Requester};
use hub_mailbox_store::{Store, StoreError};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HandshakeAdmissionPolicy,
    HubProtocol, HubRouterBuildError, HubRouterBuilder, IrohEndpointAddr, LinkPreviewHandler,
    LinkPreviewProvider, ProtocolLimits, RelayChoice,
    mailbox::{AuthenticatedEndpoints, MailboxHandler, ServiceError},
};
use std::{net::SocketAddr, num::NonZeroU16, path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::watch, task::JoinHandle};

const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(12);

#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod tests;

/// Explicit runtime inputs, with no additional serialized or signed config body.
pub struct ServeOptions {
    /// Private allocation owners; empty permits open signup.
    pub allowed_accounts: std::collections::BTreeSet<hub_core::ids::AccountId>,
    /// Public or isolated loopback transport; the shared factory enforces it.
    pub mode: EndpointMode,
    /// Stable UDP bind port; absent means the shared factory chooses one.
    pub bind_port: Option<NonZeroU16>,
    /// Configured relay authority; service hints never change this trust choice.
    pub relays: RelayChoice,
    /// UTF-8 signed service region, at most 32 bytes.
    pub region: String,
    /// Existing R5 HTTPS gateway, or None to advertise push as unavailable.
    pub push_gateway: Option<String>,
    /// Combined message/ledger cache bytes, checked against the reference ceiling.
    pub cache_bytes: usize,
    /// Loopback stats listener; absent keeps the endpoint off.
    pub stats_listen: Option<SocketAddr>,
    /// Optional local GeoIP CSV; absent keeps country counts off.
    pub stats_geoip: Option<PathBuf>,
    /// Serves the link preview protocol on the same listener.
    pub link_previews: bool,
}
impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            allowed_accounts: Default::default(),
            mode: EndpointMode::Public,
            bind_port: None,
            relays: RelayChoice::Default,
            region: String::new(),
            push_gateway: None,
            cache_bytes: 512 * 1024 * 1024,
            stats_listen: None,
            stats_geoip: None,
            link_previews: true,
        }
    }
}

/// A startup/shutdown failure never changes the configured identity or deletes data.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// Stable identity/configuration could not be loaded.
    #[error(transparent)]
    Host(#[from] HostError),
    /// Advertised region/routing bounds are invalid.
    #[error(transparent)]
    Config(#[from] ServiceConfigError),
    /// The native clock cannot produce a usable reading.
    #[error("mailbox clock is unavailable")]
    Clock,
    /// Native random incarnation entropy is unavailable or returned zero.
    #[error("mailbox incarnation entropy is unavailable")]
    Entropy,
    /// Persistent current-format custody/ledger opening failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Protocol worker construction failed.
    #[error(transparent)]
    Service(#[from] ServiceStartError),
    /// The shared transport could not bind the configured sockets.
    #[error("mailbox endpoint could not bind: {0}")]
    Bind(#[from] iroh::endpoint::BindError),
    /// The current protocol could not register on the shared router.
    #[error(transparent)]
    Router(#[from] HubRouterBuildError),
    /// Configured R5 gateway construction failed.
    #[error(transparent)]
    Push(#[from] PushAdapterError),
    /// A blocking startup or owned background worker failed.
    #[error("mailbox host worker failed")]
    Worker(#[from] tokio::task::JoinError),
    /// Startup or shutdown exceeded its fixed allowance.
    #[error("mailbox host deadline elapsed")]
    Timeout,
    /// Protocol work could not finish its graceful shutdown.
    #[error(transparent)]
    Drain(#[from] ServiceError),
    /// The transport could not complete shutdown.
    #[error("mailbox router shutdown failed")]
    RouterShutdown,
    /// The stats listener must be loopback only.
    #[error("mailbox stats listener must be loopback")]
    StatsLoopback,
    /// The stats listener could not bind.
    #[error("mailbox stats listener could not bind: {0}")]
    StatsBind(#[from] std::io::Error),
    /// The local GeoIP table could not be read or parsed.
    #[error("mailbox stats GeoIP: {0}")]
    StatsGeoIp(String),
    /// The link preview service's web client could not be built.
    #[error("mailbox link preview service could not start: {0}")]
    LinkPreview(#[from] FetchError),
}

/// What the store may hold in `directory`: the free space and what its files take already.
fn store_room(directory: &std::path::Path) -> Result<u64, std::io::Error> {
    let held = [MESSAGE_FILE, LEDGER_FILE]
        .iter()
        .filter_map(|name| std::fs::metadata(directory.join(name)).ok())
        .map(|file| file.len())
        .sum::<u64>();
    Ok(crate::mailbox::native_capacity_probe(directory)?.saturating_add(held))
}

/// SRV-05 operator path: with the service stopped, trust the host's current
/// clock again even though it is behind the persisted floor (a far-future boot
/// left it there). Item deadlines and replay fences stay as they are. A steady
/// clock also settles on its own after a while; this is the immediate path.
pub fn acknowledge_clock_correction(
    identity: &Arc<HostIdentity>,
) -> Result<hub_mailbox_store::ClockHealth, ServeError> {
    let clock = crate::system_clock();
    let sample = clock().ok_or(ServeError::Clock)?;
    let config = identity.service_config(clock)?;
    let mut store_config = config.store_config(identity.store_id());
    store_config.fit_to_disk(store_room(identity.directory())?);
    let mut incarnation = [0; 16];
    getrandom::fill(&mut incarnation).map_err(|_| ServeError::Entropy)?;
    if incarnation == [0; 16] {
        return Err(ServeError::Entropy);
    }
    let store = Store::open(
        identity.directory().join(MESSAGE_FILE),
        identity.directory().join(LEDGER_FILE),
        store_config,
        sample,
        incarnation,
    )?;
    Ok(store.acknowledge_clock_correction(sample)?.into_outcome())
}

/// Owns the sole mailbox listener and one optional content-free R5 dispatch loop.
pub struct HostedService {
    router: iroh::protocol::Router,
    service: Arc<Service>,
    stop: watch::Sender<bool>,
    push: Option<JoinHandle<()>>,
    stats: Option<JoinHandle<std::io::Result<()>>>,
    stats_stop: Option<watch::Sender<bool>>,
}
impl HostedService {
    /// Opens current custody, binds once and registers the current mailbox handler and, unless
    /// [`ServeOptions::link_previews`] is off, the link preview handler.
    /// Public relay readiness has a single 30-second startup allowance. Cancellation
    /// leaves stable identities and any committed data untouched.
    pub async fn start(
        identity: Arc<HostIdentity>,
        options: ServeOptions,
    ) -> Result<Self, ServeError> {
        let clock = crate::system_clock();
        let sample = clock().ok_or(ServeError::Clock)?;
        let relays = if options.mode == EndpointMode::LocalOnly {
            Vec::new()
        } else {
            let urls = if options.relays == RelayChoice::Default {
                hub_net::default_relay_map().urls::<Vec<_>>()
            } else {
                options.relays.preferred_urls()
            };
            urls.into_iter()
                .map(|url| url.to_string().into_bytes())
                .collect::<Vec<_>>()
        };
        let hint = relays
            .first()
            .filter(|bytes| bytes.len() <= 256)
            .cloned()
            .unwrap_or_default();
        let geoip = match options.stats_geoip.as_deref() {
            Some(path) => {
                let text = std::fs::read_to_string(path).map_err(|error| {
                    ServeError::StatsGeoIp(format!("{}: {error}", path.display()))
                })?;
                Some(Arc::new(hub_ops_stats::GeoIp::parse(&text).map_err(
                    |error| ServeError::StatsGeoIp(error.to_string()),
                )?))
            }
            None => None,
        };
        let stats_listener = match options.stats_listen {
            Some(address) => {
                if !address.ip().is_loopback() {
                    return Err(ServeError::StatsLoopback);
                }
                Some(tokio::net::TcpListener::bind(address).await?)
            }
            None => None,
        };
        let config = identity
            .service_config(Arc::clone(&clock))?
            .routing(&options.region, relays, hint)?
            .allowed_accounts(options.allowed_accounts)
            .push_enabled(options.push_gateway.is_some())
            .stats_enabled(options.stats_listen.is_some())
            .stats_geoip(geoip);
        let mut store_config = config.store_config(identity.store_id());
        store_config.cache_bytes = options.cache_bytes;
        store_config.fit_to_disk(store_room(identity.directory())?);
        let message = identity.directory().join(MESSAGE_FILE);
        let ledger = identity.directory().join(LEDGER_FILE);
        let mut incarnation = [0; 16];
        getrandom::fill(&mut incarnation).map_err(|_| ServeError::Entropy)?;
        if incarnation == [0; 16] {
            return Err(ServeError::Entropy);
        }
        let store = tokio::task::spawn_blocking(move || {
            Store::open(message, ledger, store_config, sample, incarnation)
        })
        .await??;
        let service = Service::new(Arc::new(store), config)?;
        let gateway = options
            .push_gateway
            .as_deref()
            .map(|url| PushGateway::new(url, identity.endpoint_key()))
            .transpose()?;
        let link_previews = options
            .link_previews
            .then(|| PreviewService::new(PreviewConfig::production()).map(Arc::new))
            .transpose()?;
        let mut endpoint_config =
            EndpointConfig::new(identity.endpoint_key(), options.mode).relays(options.relays);
        if let Some(port) = options.bind_port {
            endpoint_config = if options.mode == EndpointMode::LocalOnly {
                endpoint_config.local_port(port)
            } else {
                endpoint_config.bind_port(port)
            };
        }
        let endpoint = tokio::time::timeout(START_TIMEOUT, endpoint_config.bind())
            .await
            .map_err(|_| ServeError::Timeout)??;
        // MB-7: endpoints that authenticated here use the established connection lane.
        let known = hub_net::KnownPeerEndpoints::default();
        // Endpoints that authenticated a mailbox session lately: the link preview service's users.
        let authenticated = AuthenticatedEndpoints::default();
        let mut router = HubRouterBuilder::new(endpoint)
            .with_handshake_admission(HandshakeAdmissionPolicy::MAILBOX_SERVICE)
            .with_known_peers(known.clone())
            .accept_handler_with_limits(
                HubProtocol::Mailbox,
                MailboxHandler::new(Arc::clone(&service))
                    .with_known_peers(known)
                    .with_authenticated_endpoints(authenticated.clone()),
                ProtocolLimits::mailbox_service(),
            )?;
        if let Some(previews) = &link_previews {
            router = router.accept_handler_with_limits(
                HubProtocol::LinkPreview,
                LinkPreviewHandler::new(LinkPreviews {
                    service: Arc::clone(previews),
                    authenticated,
                }),
                ProtocolLimits::link_preview_service(),
            )?;
        }
        let router = router.spawn()?;
        let (stop, cancelled) = watch::channel(false);
        let mut hosted = Self {
            router,
            service,
            stop,
            push: None,
            stats: None,
            stats_stop: None,
        };
        if options.mode != EndpointMode::LocalOnly
            && tokio::time::timeout(START_TIMEOUT, hosted.router.endpoint().online())
                .await
                .is_err()
        {
            let _ = hosted.shutdown().await;
            return Err(ServeError::Timeout);
        }
        if let Some(gateway) = gateway {
            hosted.push = Some(spawn_push(gateway, Arc::clone(&hosted.service), cancelled));
        }
        if let Some(listener) = stats_listener {
            let (stats_stop, stopped) = watch::channel(false);
            let state = StatsState {
                service: Arc::clone(&hosted.service),
                link_previews,
            };
            hosted.stats = Some(tokio::spawn(serve_stats(listener, state, stopped)));
            hosted.stats_stop = Some(stats_stop);
        }
        Ok(hosted)
    }

    /// Current transport address; the endpoint's discovery and relays remain shared.
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.router.endpoint().addr()
    }

    /// Current service for local admin diagnostics; this grants no account actor.
    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    /// Stops optional wake dispatch, drains admitted work, then closes the listener.
    /// Live store-only work retains its directory lock even if a deadline expires.
    pub async fn shutdown(mut self) -> Result<(), ServeError> {
        let _ = self.stop.send(true);
        if let Some(stop) = self.stats_stop.take() {
            let _ = stop.send(true);
        }
        let deadline = tokio::time::Instant::now() + STOP_TIMEOUT;
        let drain = tokio::time::timeout_at(deadline, self.service.shutdown()).await;
        let router = tokio::time::timeout_at(deadline, self.router.shutdown()).await;
        let push = if let Some(task) = self.push.take() {
            Some(tokio::time::timeout_at(deadline, task).await)
        } else {
            None
        };
        let stats = if let Some(task) = self.stats.take() {
            Some(tokio::time::timeout_at(deadline, task).await)
        } else {
            None
        };
        drain.map_err(|_| ServeError::Timeout)??;
        router
            .map_err(|_| ServeError::Timeout)?
            .map_err(|_| ServeError::RouterShutdown)?;
        if let Some(result) = push {
            result.map_err(|_| ServeError::Timeout)??;
        }
        if let Some(result) = stats {
            result.map_err(|_| ServeError::Timeout)???;
        }
        Ok(())
    }
}

impl Drop for HostedService {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        let endpoint = self.router.endpoint().clone();
        if !endpoint.is_closed()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(async move {
                endpoint.close().await;
            });
        }
    }
}

/// Answers the link preview protocol from one shared service, for endpoints that authenticated
/// a mailbox session here in the last day only (which the mailbox handler names, with the
/// allocation each proved): any other endpoint is answered busy, so the service is no open fetch
/// proxy for every iroh node. A requester is keyed by that allocation, never by its free endpoint
/// id, and an established one keeps the reserved half of the shared limits (MBX-03). Nothing
/// about a request is logged.
#[derive(Debug)]
struct LinkPreviews {
    service: Arc<PreviewService>,
    authenticated: AuthenticatedEndpoints,
}

impl LinkPreviewProvider for LinkPreviews {
    async fn preview(
        &self,
        peer: AuthenticatedTransportPeer,
        request: LinkPreviewRequest,
    ) -> LinkPreviewResponse {
        let node = peer.endpoint_id().into_bytes();
        let Some(who) = self.authenticated.get(&node) else {
            return self.service.answer_busy(&request);
        };
        let requester = Requester {
            key: who.account,
            established: who.established,
        };
        self.service.preview_for(requester, &request).await
    }
}

/// What `/stats` reports: the mailbox's snapshot, and the link preview counts when served.
#[derive(Clone)]
struct StatsState {
    service: Arc<Service>,
    link_previews: Option<Arc<PreviewService>>,
}

async fn serve_stats(
    listener: tokio::net::TcpListener,
    state: StatsState,
    mut stop: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let router = axum::Router::new()
        .route("/stats", axum::routing::get(stats_body))
        .with_state(state);
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            let _ = stop.changed().await;
        })
        .await
}

async fn stats_body(
    axum::extract::State(state): axum::extract::State<StatsState>,
) -> axum::response::Response {
    let mut snapshot = state.service.stats_snapshot();
    if let Some(previews) = &state.link_previews {
        let counts = previews.counters();
        for (name, value) in [
            ("mailbox.link_previews.requests", counts.requests),
            ("mailbox.link_previews.previews", counts.previews),
            ("mailbox.link_previews.refused", counts.refused),
            ("mailbox.link_previews.unavailable", counts.unavailable),
            ("mailbox.link_previews.busy", counts.busy),
        ] {
            snapshot.counters.push(hub_ops_stats::CounterSample::new(
                name,
                "requests",
                hub_ops_stats::CounterKind::Counter,
                value,
            ));
        }
    }
    match serde_json::to_vec(&snapshot) {
        Ok(body) => (
            [(
                axum::http::header::CONTENT_TYPE,
                "application/json; charset=utf-8",
            )],
            body,
        )
            .into_response(),
        Err(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn spawn_push(
    gateway: PushGateway,
    service: Arc<Service>,
    cancel: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        run_push(|| gateway.flush_turn(&service), cancel).await;
    })
}

async fn run_push<F, Fut>(mut flush: F, mut cancel: watch::Receiver<bool>)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<PushDispatchTurn, PushAdapterError>>,
{
    let mut delay = Duration::ZERO;
    loop {
        tokio::select! {
            biased;
            _ = cancel.changed() => break,
            _ = async {
                if delay.is_zero() {
                    // Give cancellation, custody and other foreground tasks a turn
                    // between bounded batches, even with a continuously full queue.
                    tokio::task::yield_now().await;
                } else {
                    tokio::time::sleep(delay).await;
                }
            } => {}
        }
        let result = tokio::select! {
            biased;
            _ = cancel.changed() => break,
            result = flush() => result,
        };
        delay = match result {
            Ok(turn) => turn.retry_after.unwrap_or_else(|| {
                if turn.attempted == 0 {
                    Duration::from_secs(1)
                } else {
                    Duration::ZERO
                }
            }),
            Err(error) => {
                tracing::warn!(error = ?error, "mailbox wake dispatch failed");
                Duration::from_secs(1)
            }
        };
    }
}
