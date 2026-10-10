//! Friend-held public authority is discovered only on evidence: a failed
//! delivery to an accepted friend. Each friend's lookup cooldown survives
//! restarts, and lookups stay bounded in number and rate.
use super::*;
use hub_core::{
    mailbox::MailboxOutcomeResponse,
    restore_locator::RecoveryHolderHint,
    wire::{ContactState, MailboxOperation, MailboxOutcome, WireVersion},
};
use hub_net::{
    EndpointMode, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint,
    IrohEndpointAddr, MailboxPeer, MailboxProtocolHandler, MailboxProtocolRequest,
    MailboxProtocolResponse, MailboxProtocolService, MailboxProtocolServiceError,
    ProtocolAcceptError, ProtocolLimits, read_wire_body,
    short_code_registry::{PkarrShortCodeRegistry, ShortCodeRegistryError},
    write_wire_body,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

/// The routes a restore locator or holder hint names. Privacy mode (relays
/// only) names no IP address.
pub(crate) fn route_hints(
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
    let addr = endpoint.addr();
    let mut ips = if mode == EndpointMode::RelayOnly {
        Vec::new()
    } else {
        addr.ip_addrs()
            .map(|address| address.to_string())
            .collect::<Vec<_>>()
    };
    ips.sort();
    ips.dedup();
    let mut relays = addr
        .relay_urls()
        .map(|url| url.to_string())
        .collect::<Vec<_>>();
    relays.sort();
    relays.dedup();
    (
        hub_core::manifest::DirectAddresses::new(
            ips.into_iter()
                .take(1)
                .filter_map(|address| hub_core::bounded::BoundedString::new(address).ok())
                .collect(),
        )
        .expect("one bounded hint"),
        hub_core::manifest::RelayUrls::new(
            relays
                .into_iter()
                .filter(|url| url.len() <= 192)
                .take(1)
                .filter_map(|url| hub_core::bounded::BoundedString::new(url).ok())
                .collect(),
        )
        .expect("one bounded relay"),
    )
}

pub(crate) struct FriendRecoveryHints {
    sender: broadcast::Sender<(AccountId, AccountId)>,
}
impl Default for FriendRecoveryHints {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(64);
        Self { sender }
    }
}
impl crate::HubApp {
    pub(crate) fn signal_friend_recovery_probe(&self, local: AccountId, peer: AccountId) {
        let _ = self.friend_recovery_hints.sender.send((local, peer));
    }
}

pub(crate) struct FriendHistoryService {
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
}
impl std::fmt::Debug for FriendHistoryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FriendHistoryService")
            .field("local", &self.local)
            .finish()
    }
}
impl MailboxProtocolService for FriendHistoryService {
    async fn handle(
        &self,
        peer: MailboxPeer,
        request: MailboxProtocolRequest,
    ) -> Result<MailboxProtocolResponse, MailboxProtocolServiceError> {
        let MailboxProtocolRequest::RecoveryRead {
            request_id,
            request,
        } = request
        else {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        };
        let app = Arc::clone(&self.app);
        let local = self.local;
        let endpoint = self.endpoint;
        let claimant = peer.transport().endpoint_id();
        let limit = request.unsigned.limit;
        let history = tokio::task::spawn_blocking(move || {
            app.store()
                .prepare_peer_account_restore_history(local, &request, claimant, endpoint)
        })
        .await
        .map_err(|_| MailboxProtocolServiceError::Rejected("recovery worker stopped"))?
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
        match history {
            Some(history) => MailboxProtocolResponse::from_recovery_history(
                history.snapshot().clone(),
                history.governance(),
                limit,
            ),
            None => Ok(MailboxProtocolResponse::Outcome {
                operation: MailboxOperation::RECOVERY_READ,
                request_id,
                response: MailboxOutcomeResponse {
                    version: WireVersion::new(),
                    outcome: MailboxOutcome::NOT_FOUND,
                    ext: Default::default(),
                },
            }),
        }
    }
}
pub(crate) fn history_handler(
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
) -> MailboxProtocolHandler<FriendHistoryService> {
    MailboxProtocolHandler::new_friend_recovery(FriendHistoryService {
        app,
        local,
        endpoint,
    })
}

/// The holders one restore attempt takes hints from.
const MAX_RENDEZVOUS_SOURCES: usize = 64;

#[derive(Clone, Debug)]
pub(crate) struct RendezvousHandler {
    pub(crate) account: AccountId,
    pub(crate) nonce: [u8; 32],
    pub(crate) candidates: mpsc::Sender<IrohEndpointAddr>,
    /// The holders this attempt already queued: each source endpoint queues
    /// one candidate, and at most [`MAX_RENDEZVOUS_SOURCES`] do.
    pub(crate) sources: Arc<Mutex<BTreeSet<IrohEndpointId>>>,
}
fn source_refused(sources: &BTreeSet<IrohEndpointId>, source: IrohEndpointId) -> bool {
    sources.len() >= MAX_RENDEZVOUS_SOURCES || sources.contains(&source)
}
impl HubProtocolHandler for RendezvousHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let source = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        if source_refused(
            &self.sources.lock().unwrap_or_else(PoisonError::into_inner),
            source,
        ) {
            return Err(ProtocolAcceptError::from_err(std::io::Error::other(
                "restore hint source limit",
            )));
        }
        let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
        let mut stream = connection.accept_bi().await.map_err(|_| {
            ProtocolAcceptError::from_err(std::io::Error::other("restore hint stream"))
        })?;
        let hint: RecoveryHolderHint = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint frame"))
            })?;
        hint.validate_at(now()).map_err(|_| {
            ProtocolAcceptError::from_err(std::io::Error::other("restore hint expired"))
        })?;
        if hint.recovered_account_id != self.account
            || hint.restore_nonce != self.nonce
            || hint.holder_endpoint_id.as_bytes() != connection.remote_id().as_bytes()
        {
            return Err(ProtocolAcceptError::from_err(std::io::Error::other(
                "restore hint binding",
            )));
        }
        stream
            .require_request_end(limits.frame_read_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint end"))
            })?;
        let destination = hub_net::endpoint_addr_from_hints(
            hint.holder_endpoint_id,
            &hint.direct_addresses,
            &hint.relay_urls,
        )
        .map_err(|_| ProtocolAcceptError::from_err(std::io::Error::other("restore hint route")))?;
        {
            let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
            if source_refused(&sources, source) {
                return Err(ProtocolAcceptError::from_err(std::io::Error::other(
                    "restore hint source limit",
                )));
            }
            if self.candidates.try_send(destination).is_ok() {
                sources.insert(source);
            }
        }
        stream
            .finish_response(limits.frame_write_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint finish"))
            })?;
        Ok(())
    }
}

/// A friend's restore locator is looked up at most once in this long, across restarts.
const PROBE_COOLDOWN_MS: u64 = 30 * 60 * 1_000;
/// The rolling window the lookup budget counts in.
const PROBE_WINDOW_MS: u64 = 60 * 60 * 1_000;
/// Lookups in one window, whichever friends they are for.
const MAX_PROBES_PER_WINDOW: u32 = 32;
/// Friends whose cooldown is kept; the one ending first is forgotten first.
const MAX_REMEMBERED_PROBES: usize = 256;
const MAX_ACTIVE_PROBES: usize = 4;
const MAX_QUEUED_PROBES: usize = 128;
const PROBES_FILE: &str = "friend-recovery-probes.bin";
const STAGED_PROBES_FILE: &str = "friend-recovery-probes.bin.tmp";
const PROBES_MAGIC: &[u8; 8] = b"HUBFRP1\0";
const PROBE_ENTRY_BYTES: usize = 32 + 8;
const MAX_PROBES_FILE_BYTES: usize = PROBES_MAGIC.len() + MAX_REMEMBERED_PROBES * PROBE_ENTRY_BYTES;

/// When each friend's restore locator may be looked up again, and the
/// window's lookup budget. Only the cooldowns are kept on disk: a restart
/// never makes a friend's lookup due again.
#[derive(Debug, Default, PartialEq, Eq)]
struct ProbeSchedule {
    cooldowns: BTreeMap<AccountId, u64>,
    window_start_ms: u64,
    window_probes: u32,
}

impl ProbeSchedule {
    /// Admits one lookup of `peer` at `now_ms` and starts its cooldown;
    /// refused while that cooldown or the window's budget runs.
    fn admit(&mut self, peer: AccountId, now_ms: u64) -> bool {
        if self
            .cooldowns
            .get(&peer)
            .is_some_and(|until| *until > now_ms)
        {
            return false;
        }
        if now_ms < self.window_start_ms || now_ms - self.window_start_ms >= PROBE_WINDOW_MS {
            self.window_start_ms = now_ms;
            self.window_probes = 0;
        }
        if self.window_probes >= MAX_PROBES_PER_WINDOW {
            return false;
        }
        self.window_probes += 1;
        self.cooldowns.retain(|_, until| *until > now_ms);
        if self.cooldowns.len() >= MAX_REMEMBERED_PROBES
            && let Some(first) = self
                .cooldowns
                .iter()
                .min_by_key(|(_, until)| **until)
                .map(|(peer, _)| *peer)
        {
            self.cooldowns.remove(&first);
        }
        self.cooldowns
            .insert(peer, now_ms.saturating_add(PROBE_COOLDOWN_MS));
        true
    }

    fn encode(&self) -> Vec<u8> {
        let mut encoded =
            Vec::with_capacity(PROBES_MAGIC.len() + self.cooldowns.len() * PROBE_ENTRY_BYTES);
        encoded.extend_from_slice(PROBES_MAGIC);
        for (peer, until) in &self.cooldowns {
            encoded.extend_from_slice(peer.as_bytes());
            encoded.extend_from_slice(&until.to_be_bytes());
        }
        encoded
    }

    /// Anything unreadable is an empty schedule: at worst a friend is looked
    /// up once more. A cooldown never ends later than a full one from
    /// `now_ms`, so a clock set back cannot stretch it.
    fn decode(bytes: &[u8], now_ms: u64) -> Self {
        let Some(entries) = bytes.strip_prefix(PROBES_MAGIC.as_slice()) else {
            return Self::default();
        };
        if bytes.len() > MAX_PROBES_FILE_BYTES || !entries.len().is_multiple_of(PROBE_ENTRY_BYTES) {
            return Self::default();
        }
        let latest = now_ms.saturating_add(PROBE_COOLDOWN_MS);
        let cooldowns = entries
            .chunks_exact(PROBE_ENTRY_BYTES)
            .filter_map(|entry| {
                let (peer, until) = entry.split_at(32);
                let peer = AccountId::from_bytes(peer.try_into().ok()?);
                let until = u64::from_be_bytes(until.try_into().ok()?);
                (until > now_ms).then_some((peer, until.min(latest)))
            })
            .collect();
        Self {
            cooldowns,
            ..Self::default()
        }
    }

    fn load(data_dir: &Path, now_ms: u64) -> Self {
        let path = data_dir.join(PROBES_FILE);
        let fits = std::fs::metadata(&path)
            .is_ok_and(|metadata| metadata.len() <= MAX_PROBES_FILE_BYTES as u64);
        if !fits {
            return Self::default();
        }
        std::fs::read(&path).map_or_else(|_| Self::default(), |bytes| Self::decode(&bytes, now_ms))
    }

    /// Replaces the file in one rename: a crash leaves the old or the new
    /// cooldowns, never a torn file.
    fn store(&self, data_dir: &Path) -> std::io::Result<()> {
        use std::io::Write as _;
        let staged = data_dir.join(STAGED_PROBES_FILE);
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(&self.encode())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&staged, data_dir.join(PROBES_FILE))
    }
}

fn accepted_friend(app: &crate::HubApp, local: AccountId, peer: AccountId) -> bool {
    app.network_route_changes
        .projection(local)
        .is_some_and(|projection| {
            let contacts = projection.checkpoint().snapshot.id_body.contacts.as_slice();
            contacts
                .binary_search_by(|contact| contact.peer_account.cmp(&peer))
                .is_ok_and(|index| contacts[index].state == ContactState::ACCEPTED)
        })
}

/// Looks `peer`'s restore locator up and, when one is live, tells the
/// restoring device where this holder answers. `Ok(false)`: no restore runs.
async fn probe(
    registry: Arc<PkarrShortCodeRegistry>,
    endpoint: IrohEndpoint,
    mode: EndpointMode,
    peer: AccountId,
) -> Result<bool, ShortCodeRegistryError> {
    let Some(locator) = registry.resolve_restore_locator(peer, now()).await? else {
        return Ok(false);
    };
    let destination = hub_net::endpoint_addr_from_hints(
        locator.claimant_endpoint_id,
        &locator.direct_addresses,
        &locator.relay_urls,
    )
    .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    let connection = HubDialer::new(HubProtocol::RestoreRendezvous)
        .connect(&endpoint, destination)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    let mut stream = connection
        .open_bi()
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    let (direct_addresses, relay_urls) = route_hints(&endpoint, mode);
    let hint = RecoveryHolderHint {
        version: WireVersion::new(),
        recovered_account_id: peer,
        restore_nonce: locator.nonce,
        holder_endpoint_id: IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        expires_at_ms: locator.expires_at_ms,
        direct_addresses,
        relay_urls,
    };
    let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
    write_wire_body(stream.send_mut(), &hint, limits.frame_write_timeout)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    stream
        .finish_request()
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    stream
        .require_response_end(limits.frame_read_timeout)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    Ok(true)
}

pub(crate) struct FriendRecoveryDiscovery {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}
impl FriendRecoveryDiscovery {
    pub(crate) fn spawn(
        app: &Arc<crate::HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        local: AccountId,
    ) -> Self {
        let cancel = CancellationToken::new();
        let mut receiver = app.friend_recovery_hints.sender.subscribe();
        let weak = Arc::downgrade(app);
        let data_dir = app.store().data_dir().to_path_buf();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let Ok(registry) = PkarrShortCodeRegistry::new(&endpoint) else {
                return;
            };
            let registry = Arc::new(registry);
            let mut schedule = ProbeSchedule::load(&data_dir, now());
            let mut queued = BTreeSet::<AccountId>::new();
            let mut active = JoinSet::new();
            loop {
                while active.len() < MAX_ACTIVE_PROBES {
                    let Some(peer) = queued.pop_first() else {
                        break;
                    };
                    if !schedule.admit(peer, now()) {
                        continue;
                    }
                    if let Err(error) = schedule.store(&data_dir) {
                        tracing::debug!(?error, "friend restore lookup cooldowns were not saved");
                    }
                    active.spawn(probe(Arc::clone(&registry), endpoint.clone(), mode, peer));
                }
                tokio::select! {
                    _ = token.cancelled() => break,
                    event = receiver.recv() => match event {
                        Ok((account, peer)) if account == local => {
                            let Some(app) = weak.upgrade() else {
                                break;
                            };
                            if queued.len() < MAX_QUEUED_PROBES
                                && accepted_friend(&app, local, peer)
                            {
                                queued.insert(peer);
                            }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    Some(result) = active.join_next(), if !active.is_empty() => {
                        if let Ok(Err(error)) = result {
                            tracing::debug!(?error, "friend restore locator lookup failed");
                        }
                    }
                }
            }
            active.abort_all();
            while active.join_next().await.is_some() {}
        });
        Self {
            cancel,
            task: Some(task),
        }
    }
    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for FriendRecoveryDiscovery {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn a_friend_lookup_waits_out_its_cooldown_across_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let start = 1_000_000;
        let mut schedule = ProbeSchedule::load(directory.path(), start);
        assert!(schedule.admit(peer(1), start));
        assert!(
            !schedule.admit(peer(1), start + 1),
            "a second failed delivery does not look the friend up again"
        );
        schedule.store(directory.path()).unwrap();
        let mut restarted = ProbeSchedule::load(directory.path(), start + 2);
        assert!(
            !restarted.admit(peer(1), start + 2),
            "a restart keeps the cooldown"
        );
        assert!(restarted.admit(peer(2), start + 2));
        assert!(restarted.admit(peer(1), start + PROBE_COOLDOWN_MS));
    }

    #[test]
    fn lookups_stay_within_the_window_budget() {
        let start = 5_000_000;
        let mut schedule = ProbeSchedule::default();
        let admitted = (0..=u8::MAX)
            .filter(|byte| schedule.admit(peer(*byte), start))
            .count();
        assert_eq!(admitted, MAX_PROBES_PER_WINDOW as usize);
        assert!(schedule.admit(peer(200), start + PROBE_WINDOW_MS));
    }

    #[test]
    fn remembered_cooldowns_stay_bounded() {
        let now_ms = 10_000_000;
        let remembered = |index: usize| {
            let mut id = [7; 32];
            id[..2].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
            AccountId::from_bytes(id)
        };
        let mut full = PROBES_MAGIC.to_vec();
        for index in 0..MAX_REMEMBERED_PROBES {
            full.extend_from_slice(remembered(index).as_bytes());
            full.extend_from_slice(&(now_ms + 1 + index as u64).to_be_bytes());
        }
        let mut schedule = ProbeSchedule::decode(&full, now_ms);
        assert_eq!(schedule.cooldowns.len(), MAX_REMEMBERED_PROBES);
        assert!(schedule.admit(peer(1), now_ms));
        assert_eq!(schedule.cooldowns.len(), MAX_REMEMBERED_PROBES);
        assert!(
            !schedule.cooldowns.contains_key(&remembered(0)),
            "the cooldown ending first is forgotten first"
        );
        assert!(schedule.encode().len() <= MAX_PROBES_FILE_BYTES);
    }

    #[test]
    fn an_unreadable_or_stretched_cooldown_file_is_tolerated() {
        let now_ms = 50_000_000;
        assert_eq!(
            ProbeSchedule::decode(b"not a schedule", now_ms),
            ProbeSchedule::default()
        );
        let mut stretched = PROBES_MAGIC.to_vec();
        stretched.extend_from_slice(peer(3).as_bytes());
        stretched.extend_from_slice(&u64::MAX.to_be_bytes());
        let mut torn = stretched.clone();
        torn.pop();
        assert_eq!(
            ProbeSchedule::decode(&torn, now_ms),
            ProbeSchedule::default()
        );
        let mut schedule = ProbeSchedule::decode(&stretched, now_ms);
        assert!(!schedule.admit(peer(3), now_ms + PROBE_COOLDOWN_MS - 1));
        assert!(
            schedule.admit(peer(3), now_ms + PROBE_COOLDOWN_MS),
            "a clock set back cannot stretch a cooldown"
        );
    }
}
