use std::{
    collections::BTreeMap,
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use hub_crypto::OsEntropy;
use hub_net::{EndpointMode, IrohEndpoint, IrohEndpointAddr, IrohEndpointId};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    task::{JoinError, JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

use crate::{
    HubApp,
    account_recovery::{AccountRecoveryContext, recover_from_endpoint},
};

const DISCOVERY_MAGIC: &[u8; 8] = b"HUBREC1\0";
const DISCOVERY_BYTES: usize = 8 + 32 + 32 + 1 + 16 + 2;
// Windows reserves parts of its 49_152+ dynamic range for Hyper-V/WinNAT.
// Keep Hub's bounded local discovery pool below that OS-managed range.
const DISCOVERY_PORT_START: u16 = 47_000;
const DISCOVERY_PORT_COUNT: u16 = 32;
const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(5);
const RETRY_COOLDOWN: Duration = Duration::from_secs(20);
const MAX_RECENT_PEERS: usize = 32;
const MAX_CONCURRENT_RECOVERY_DIALS: usize = 4;
const RECOVERY_DIAL_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// #1: the longest a device announces itself after its network starts, and only inside a
/// restore or recovery window ([`announce_window`]); outside one it only listens.
const ANNOUNCE_WINDOW: Duration = Duration::from_secs(10 * 60);
static RECOVERY_DIAL_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

struct RecoveryDialTasks {
    cancel: CancellationToken,
    permits: Arc<Semaphore>,
    active: BTreeMap<[u8; 32], OwnedSemaphorePermit>,
    tasks: JoinSet<[u8; 32]>,
}

impl RecoveryDialTasks {
    fn new(parent_cancel: &CancellationToken) -> Self {
        Self::with_permits(
            parent_cancel,
            Arc::clone(
                RECOVERY_DIAL_PERMITS
                    .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERY_DIALS))),
            ),
        )
    }

    fn with_permits(parent_cancel: &CancellationToken, permits: Arc<Semaphore>) -> Self {
        Self {
            cancel: parent_cancel.child_token(),
            permits,
            active: BTreeMap::new(),
            tasks: JoinSet::new(),
        }
    }

    fn try_spawn<F, Fut>(
        &mut self,
        endpoint: [u8; 32],
        attempted: &mut BTreeMap<[u8; 32], Instant>,
        attempted_at: Instant,
        task: F,
    ) -> bool
    where
        F: FnOnce(CancellationToken) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if self.active.contains_key(&endpoint) {
            return false;
        }
        let Ok(permit) = Arc::clone(&self.permits).try_acquire_owned() else {
            return false;
        };
        let cancel = self.cancel.child_token();
        self.tasks.spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => {}
                _ = task(cancel.clone()) => {}
            }
            endpoint
        });
        self.active.insert(endpoint, permit);
        attempted.insert(endpoint, attempted_at);
        true
    }

    async fn join_next(&mut self) -> Result<(), JoinError> {
        if let Some(joined) = self.tasks.join_next().await {
            let endpoint = joined?;
            self.active.remove(&endpoint);
        }
        Ok(())
    }

    async fn shutdown(mut self, mut failure: Option<JoinError>) -> Option<JoinError> {
        self.cancel.cancel();
        if tokio::time::timeout(RECOVERY_DIAL_SHUTDOWN_GRACE, async {
            while let Some(joined) = self.tasks.join_next().await {
                self.record_join(joined, false, &mut failure);
            }
        })
        .await
        .is_err()
        {
            self.tasks.abort_all();
            while let Some(joined) = self.tasks.join_next().await {
                self.record_join(joined, true, &mut failure);
            }
        }
        self.active.clear();
        failure
    }

    fn record_join(
        &mut self,
        joined: Result<[u8; 32], JoinError>,
        allow_cancelled: bool,
        failure: &mut Option<JoinError>,
    ) {
        match joined {
            Ok(endpoint) => {
                self.active.remove(&endpoint);
            }
            Err(error) if allow_cancelled && error.is_cancelled() => {}
            Err(error) => {
                let replace = match failure.as_ref() {
                    None => true,
                    Some(existing) => !existing.is_panic() && error.is_panic(),
                };
                if replace {
                    *failure = Some(error);
                }
            }
        }
    }
}

fn propagate_dial_failure(error: JoinError) -> ! {
    if error.is_panic() {
        std::panic::resume_unwind(error.into_panic());
    }
    panic!("recovery dial task cancelled unexpectedly: {error}");
}

/// #1: LAN discovery runs only on a public endpoint: a relay-only one (privacy mode) shows
/// nothing of its LAN address, and a local-only one reaches no LAN.
pub(crate) const fn runs_in(mode: EndpointMode) -> bool {
    matches!(mode, EndpointMode::Public)
}

/// #1: how long this device announces the account's recovery topic: only while it was just
/// restored (its backup search is open) or a root reconcile was asked for. Every other device
/// only listens, so the topic, endpoint and address are not broadcast for the account's life.
/// Two devices merge as soon as either hears the other.
pub(crate) fn announce_window(app: &HubApp) -> Option<Duration> {
    let restoring = app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .is_some_and(|identity| app.restore_backup_search_open(identity));
    (restoring || app.root_reconcile_restore_requested()).then_some(ANNOUNCE_WINDOW)
}

/// #1: whether an announcement received from `source`, naming `advertised`, may be dialed at
/// `now`. A remote announcement must come from the address it names, so a replayed one cannot
/// make this device dial an address of the sender's choosing; and each source address gets one
/// dial per [`RETRY_COOLDOWN`], so one sender cannot fill the recent-peer table.
fn admit_source(
    sources: &mut BTreeMap<IpAddr, Instant>,
    source: SocketAddr,
    advertised: SocketAddr,
    now: Instant,
) -> bool {
    if !source.ip().is_loopback() && source.ip() != advertised.ip() {
        return false;
    }
    sources.retain(|_, at| now.saturating_duration_since(*at) < RETRY_COOLDOWN);
    !sources.contains_key(&source.ip()) && sources.len() < MAX_RECENT_PEERS
}

pub(crate) struct AccountRecoveryDiscoveryRuntime {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl AccountRecoveryDiscoveryRuntime {
    /// Listens for the account's other root devices, and announces this one for
    /// `announce_for` ([`announce_window`]).
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        context: AccountRecoveryContext,
        announce_for: Option<Duration>,
    ) -> Result<Self, io::Error> {
        let socket = bind_socket()?;
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(
            app,
            endpoint,
            context,
            Arc::new(socket),
            announce_for.map(|window| tokio::time::Instant::now() + window),
            cancel.clone(),
        ));
        Ok(Self { cancel, task })
    }

    pub(crate) async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.task.await
    }
}

/// The first port of the pool this device can bind and broadcast from. Any
/// port's error only moves on to the next one: a port the OS reserved or
/// denies (Windows answers such a port with an access error, not
/// `AddrInUse`) says nothing about the others.
fn bind_socket() -> Result<tokio::net::UdpSocket, io::Error> {
    let mut last_error = None;
    for offset in 0..DISCOVERY_PORT_COUNT {
        #[cfg(not(test))]
        let bind_ip = Ipv4Addr::UNSPECIFIED;
        #[cfg(test)]
        let bind_ip = Ipv4Addr::LOCALHOST;
        let address = SocketAddrV4::new(bind_ip, DISCOVERY_PORT_START + offset);
        let bound = UdpSocket::bind(address).and_then(|socket| {
            socket.set_nonblocking(true)?;
            socket.set_broadcast(true)?;
            tokio::net::UdpSocket::from_std(socket)
        });
        match bound {
            Ok(socket) => return Ok(socket),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "no recovery port")))
}

fn retain_recent_attempts(attempted: &mut BTreeMap<[u8; 32], Instant>, now: Instant) {
    attempted.retain(|_, instant| now.saturating_duration_since(*instant) < RETRY_COOLDOWN);
}

async fn run(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    context: AccountRecoveryContext,
    socket: Arc<tokio::net::UdpSocket>,
    mut announce_until: Option<tokio::time::Instant>,
    cancel: CancellationToken,
) {
    let advertisement = advertisement(&context, &endpoint);
    let mut interval = tokio::time::interval(ANNOUNCE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buffer = [0_u8; DISCOVERY_BYTES];
    let mut attempted = BTreeMap::<[u8; 32], Instant>::new();
    let mut sources = BTreeMap::<IpAddr, Instant>::new();
    let mut dials = RecoveryDialTasks::new(&cancel);
    let failure = loop {
        tokio::select! {
            _ = cancel.cancelled() => break None,
            joined = dials.join_next(), if !dials.tasks.is_empty() => {
                if let Err(error) = joined {
                    break Some(error);
                }
            }
            _ = interval.tick(), if announce_until.is_some() => {
                if announce_until.is_some_and(|until| tokio::time::Instant::now() >= until) {
                    announce_until = None;
                } else {
                    announce(&socket, &advertisement).await;
                }
            }
            received = socket.recv_from(&mut buffer) => {
                let Ok((length, source)) = received else {
                    continue;
                };
                retain_recent_attempts(&mut attempted, Instant::now());
                if length != DISCOVERY_BYTES
                    || &buffer[..DISCOVERY_MAGIC.len()] != DISCOVERY_MAGIC
                    || &buffer[8..40] != context.material().topic_id().as_bytes()
                {
                    continue;
                }
                let mut endpoint_bytes = [0_u8; 32];
                endpoint_bytes.copy_from_slice(&buffer[40..72]);
                if endpoint_bytes == *endpoint.id().as_bytes()
                    || attempted.contains_key(&endpoint_bytes)
                    || attempted.len() >= MAX_RECENT_PEERS
                {
                    continue;
                }
                let Ok(peer) = IrohEndpointId::from_bytes(&endpoint_bytes) else {
                    continue;
                };
                let Some(peer_socket) = decode_socket_address(&buffer[72..]) else {
                    continue;
                };
                let now = Instant::now();
                if !admit_source(&mut sources, source, peer_socket, now) {
                    continue;
                }
                let app = Arc::clone(&app);
                let endpoint = endpoint.clone();
                let context = context.clone();
                let spawned = dials.try_spawn(
                    endpoint_bytes,
                    &mut attempted,
                    now,
                    move |_| async move {
                    let mut entropy = OsEntropy;
                    let _ = recover_from_endpoint(
                        &app,
                        &endpoint,
                        &context,
                        IrohEndpointAddr::new(peer).with_ip_addr(peer_socket),
                        &mut entropy,
                    )
                    .await;
                });
                if spawned {
                    sources.insert(source.ip(), now);
                }
            }
        }
    };
    if let Some(error) = dials.shutdown(failure).await {
        propagate_dial_failure(error);
    }
}

fn advertisement(
    context: &AccountRecoveryContext,
    endpoint: &IrohEndpoint,
) -> [u8; DISCOVERY_BYTES] {
    let mut bytes = [0_u8; DISCOVERY_BYTES];
    bytes[..8].copy_from_slice(DISCOVERY_MAGIC);
    bytes[8..40].copy_from_slice(context.material().topic_id().as_bytes());
    bytes[40..72].copy_from_slice(endpoint.id().as_bytes());
    if let Some(address) = preferred_address(&endpoint.addr()) {
        encode_socket_address(address, &mut bytes[72..]);
    }
    bytes
}

fn preferred_address(address: &IrohEndpointAddr) -> Option<SocketAddr> {
    let mut addresses = address.ip_addrs().collect::<Vec<_>>();
    addresses.sort_by_key(|address| {
        (
            address.ip().is_loopback(),
            !address.is_ipv4(),
            address.port(),
        )
    });
    addresses.into_iter().next().copied()
}

fn encode_socket_address(address: SocketAddr, destination: &mut [u8]) {
    match address.ip() {
        IpAddr::V4(ip) => {
            destination[0] = 4;
            destination[1..5].copy_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            destination[0] = 6;
            destination[1..17].copy_from_slice(&ip.octets());
        }
    }
    destination[17..19].copy_from_slice(&address.port().to_be_bytes());
}

fn decode_socket_address(encoded: &[u8]) -> Option<SocketAddr> {
    let port = u16::from_be_bytes([*encoded.get(17)?, *encoded.get(18)?]);
    if port == 0 {
        return None;
    }
    match *encoded.first()? {
        4 => Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(
                *encoded.get(1)?,
                *encoded.get(2)?,
                *encoded.get(3)?,
                *encoded.get(4)?,
            )),
            port,
        )),
        6 => {
            let octets: [u8; 16] = encoded.get(1..17)?.try_into().ok()?;
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        _ => None,
    }
}

async fn announce(socket: &tokio::net::UdpSocket, advertisement: &[u8; DISCOVERY_BYTES]) {
    for offset in 0..DISCOVERY_PORT_COUNT {
        let port = DISCOVERY_PORT_START + offset;
        let _ = socket
            .send_to(advertisement, SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .await;
        #[cfg(not(test))]
        let _ = socket
            .send_to(advertisement, SocketAddrV4::new(Ipv4Addr::BROADCAST, port))
            .await;
    }
}

#[cfg(test)]
mod task_tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tokio::sync::{Barrier, Notify};

    use super::*;

    const TEST_TIMEOUT: Duration = Duration::from_secs(2);

    async fn within_timeout<F: std::future::Future>(future: F) -> F::Output {
        tokio::time::timeout(TEST_TIMEOUT, future)
            .await
            .expect("recovery dial test timed out")
    }

    struct ActiveGuard(Arc<AtomicUsize>);

    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn recovery_dials_cap_at_four_and_capacity_does_not_spawn() {
        let parent = CancellationToken::new();
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERY_DIALS));
        let mut tasks = RecoveryDialTasks::with_permits(&parent, Arc::clone(&permits));
        let release = Arc::new(Notify::new());
        let started = Arc::new(Barrier::new(MAX_CONCURRENT_RECOVERY_DIALS + 1));
        let active = Arc::new(AtomicUsize::new(0));
        let mut attempted = BTreeMap::new();
        let attempted_at = Instant::now();

        for index in 0..MAX_CONCURRENT_RECOVERY_DIALS {
            let release = Arc::clone(&release);
            let started = Arc::clone(&started);
            let active = Arc::clone(&active);
            assert!(tasks.try_spawn(
                [index as u8; 32],
                &mut attempted,
                attempted_at,
                move |_| async move {
                    active.fetch_add(1, Ordering::SeqCst);
                    let _guard = ActiveGuard(active);
                    started.wait().await;
                    release.notified().await;
                }
            ));
        }
        within_timeout(started.wait()).await;
        assert_eq!(active.load(Ordering::SeqCst), MAX_CONCURRENT_RECOVERY_DIALS);
        assert!(!tasks.try_spawn([u8::MAX; 32], &mut attempted, attempted_at, |_| async {}));
        assert!(!tasks.active.contains_key(&[u8::MAX; 32]));
        assert!(!attempted.contains_key(&[u8::MAX; 32]));
        assert_eq!(tasks.tasks.len(), MAX_CONCURRENT_RECOVERY_DIALS);

        release.notify_one();
        within_timeout(tasks.join_next()).await.unwrap();
        assert!(tasks.try_spawn([u8::MAX; 32], &mut attempted, attempted_at, |_| async {}));
        assert!(attempted.contains_key(&[u8::MAX; 32]));
        assert!(within_timeout(tasks.shutdown(None)).await.is_none());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(permits.available_permits(), MAX_CONCURRENT_RECOVERY_DIALS);
    }

    #[tokio::test]
    async fn recovery_dial_shutdown_cancels_and_joins_every_child() {
        let parent = CancellationToken::new();
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERY_DIALS));
        let mut tasks = RecoveryDialTasks::with_permits(&parent, Arc::clone(&permits));
        let started = Arc::new(Barrier::new(MAX_CONCURRENT_RECOVERY_DIALS + 1));
        let active = Arc::new(AtomicUsize::new(0));
        let mut attempted = BTreeMap::new();
        let attempted_at = Instant::now();

        for index in 0..MAX_CONCURRENT_RECOVERY_DIALS {
            let started = Arc::clone(&started);
            let active = Arc::clone(&active);
            assert!(tasks.try_spawn(
                [index as u8; 32],
                &mut attempted,
                attempted_at,
                move |_| async move {
                    active.fetch_add(1, Ordering::SeqCst);
                    let _guard = ActiveGuard(active);
                    started.wait().await;
                    std::future::pending::<()>().await;
                }
            ));
        }
        within_timeout(started.wait()).await;
        assert_eq!(active.load(Ordering::SeqCst), MAX_CONCURRENT_RECOVERY_DIALS);

        parent.cancel();
        assert!(within_timeout(tasks.shutdown(None)).await.is_none());
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(permits.available_permits(), MAX_CONCURRENT_RECOVERY_DIALS);

        let replacement_parent = CancellationToken::new();
        let mut replacement =
            RecoveryDialTasks::with_permits(&replacement_parent, Arc::clone(&permits));
        let mut replacement_attempted = BTreeMap::new();
        assert!(replacement.try_spawn(
            [u8::MAX; 32],
            &mut replacement_attempted,
            Instant::now(),
            |_| async {}
        ));
        assert!(within_timeout(replacement.shutdown(None)).await.is_none());
        assert_eq!(permits.available_permits(), MAX_CONCURRENT_RECOVERY_DIALS);
    }

    #[tokio::test]
    async fn active_endpoint_denies_duplicate_after_cooldown_expires() {
        let parent = CancellationToken::new();
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERY_DIALS));
        let mut tasks = RecoveryDialTasks::with_permits(&parent, permits);
        let endpoint = [7_u8; 32];
        let release = Arc::new(Notify::new());
        let started = Arc::new(Barrier::new(2));
        let task_release = Arc::clone(&release);
        let task_started = Arc::clone(&started);
        let attempted_at = Instant::now();
        let mut attempted = BTreeMap::new();
        assert!(tasks.try_spawn(
            endpoint,
            &mut attempted,
            attempted_at,
            move |_| async move {
                task_started.wait().await;
                task_release.notified().await;
            }
        ));
        within_timeout(started.wait()).await;

        retain_recent_attempts(&mut attempted, attempted_at + RETRY_COOLDOWN);
        assert!(!attempted.contains_key(&endpoint));
        assert!(!tasks.try_spawn(
            endpoint,
            &mut attempted,
            attempted_at + RETRY_COOLDOWN,
            |_| async {}
        ));
        assert!(!attempted.contains_key(&endpoint));
        assert!(tasks.active.contains_key(&endpoint));

        release.notify_one();
        within_timeout(tasks.join_next()).await.unwrap();
        assert!(!tasks.active.contains_key(&endpoint));
        assert!(tasks.try_spawn(
            endpoint,
            &mut attempted,
            attempted_at + RETRY_COOLDOWN,
            |_| async {}
        ));
        assert!(attempted.contains_key(&endpoint));
        assert!(within_timeout(tasks.shutdown(None)).await.is_none());
    }

    #[tokio::test]
    async fn recovery_dial_panic_reaches_owner_join_handle() {
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_RECOVERY_DIALS));
        let owner_permits = Arc::clone(&permits);
        let owner = tokio::spawn(async move {
            let parent = CancellationToken::new();
            let mut tasks = RecoveryDialTasks::with_permits(&parent, owner_permits);
            let mut attempted = BTreeMap::new();
            assert!(
                tasks.try_spawn([9_u8; 32], &mut attempted, Instant::now(), |_| async {
                    panic!("recovery dial panic");
                })
            );
            let failure = within_timeout(tasks.join_next()).await.unwrap_err();
            let failure = within_timeout(tasks.shutdown(Some(failure)))
                .await
                .expect("child panic must survive shutdown drain");
            propagate_dial_failure(failure);
        });

        let error = within_timeout(owner).await.unwrap_err();
        assert!(error.is_panic());
        assert_eq!(permits.available_permits(), MAX_CONCURRENT_RECOVERY_DIALS);
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use hub_crypto::AccountMnemonic;
    use hub_net::EndpointMode;

    use super::*;
    use crate::{
        AccountProtocolServer, account_recovery::AccountRecoveryContext,
        pairing_authorization::load_current_governance,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn seeded(app: &HubApp) {
        app.short_codes().use_registry(Arc::new(
            hub_net::short_code_registry::MemoryShortCodeRegistry::default(),
        ));
        app.create_seeded_password_account_fixture(
            MNEMONIC,
            &hub_crypto::VaultPassword::new("discovery test"),
        );
    }

    #[tokio::test]
    async fn discovery_port_pool_supports_two_local_owners() {
        let first = bind_socket().expect("bind first discovery owner");
        let second = bind_socket().expect("bind second discovery owner");
        let first_port = first.local_addr().expect("first discovery address").port();
        let second_port = second
            .local_addr()
            .expect("second discovery address")
            .port();
        let end = DISCOVERY_PORT_START + DISCOVERY_PORT_COUNT;

        assert!((DISCOVERY_PORT_START..end).contains(&first_port));
        assert!((DISCOVERY_PORT_START..end).contains(&second_port));
        assert_ne!(first_port, second_port);
    }

    #[tokio::test]
    async fn lan_discovery_joins_independent_seed_devices() {
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = Arc::new(HubApp::open(Some(first_directory.path())).unwrap());
        let second = Arc::new(HubApp::open(Some(second_directory.path())).unwrap());
        seeded(&first);
        seeded(&second);
        let material = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_recovery_material()
            .unwrap();
        let first_context = AccountRecoveryContext::load(&first, material.clone()).unwrap();
        let second_context = AccountRecoveryContext::load(&second, material).unwrap();
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let relays = hub_net::RelayChoice::Custom(
            hub_net::CustomRelays::parse(&[format!("https://127.0.0.1:{port}")]).unwrap(),
        );
        let first_server = hub_net::EndpointConfig::with_local_test_network(
            Some(relays.clone()),
            AccountProtocolServer::start(Arc::clone(&first), EndpointMode::Public),
        )
        .await
        .unwrap();
        let second_server = hub_net::EndpointConfig::with_local_test_network(
            Some(relays),
            AccountProtocolServer::start(Arc::clone(&second), EndpointMode::Public),
        )
        .await
        .unwrap();
        let first_discovery = AccountRecoveryDiscoveryRuntime::spawn(
            Arc::clone(&first),
            first_server.endpoint().clone(),
            first_context.clone(),
            Some(ANNOUNCE_WINDOW),
        )
        .unwrap();
        let second_discovery = AccountRecoveryDiscoveryRuntime::spawn(
            Arc::clone(&second),
            second_server.endpoint().clone(),
            second_context,
            None,
        )
        .unwrap();

        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let governance =
                    load_current_governance(first.store(), first_context.account_id()).unwrap();
                if governance
                    .complete()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .id_body
                    .active_devices
                    .len()
                    == 2
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();

        first_discovery.shutdown().await.unwrap();
        second_discovery.shutdown().await.unwrap();
        first_server.shutdown().await.unwrap();
        second_server.shutdown().await.unwrap();
    }
}
