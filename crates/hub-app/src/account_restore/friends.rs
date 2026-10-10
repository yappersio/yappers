//! Friend-assisted restore (P-ACCOUNT-BACKUP, "Restore locators", where the design and its
//! limits are written down; wire shapes in `hub_core::restore_locator`, secrets in
//! `hub_crypto::restore_rendezvous`).
//!
//! [`FriendRecoveryDiscovery`] runs beside the account network and does two things:
//!
//! - Grants. A device that holds the account root hands each accepted, unblocked contact this
//!   account's restore rendezvous grant through the friend packet lane, whose outbox retry and
//!   mailbox copy carry it to a friend that is offline ([`hand_out_grants`]). The store records
//!   the locator key each contact was sent, so a grant goes once per friendship and again only
//!   after the contact is forgotten and accepted anew. The root is opened only while a contact
//!   is due a grant; the secrets derived from it stay in memory for the session.
//! - Lookups. A friend's restore locator is looked up only on evidence -- a failed delivery to
//!   that accepted friend -- and only with the grant that friend gave, under the key the grant
//!   names, which no relay can link to the friend's account. Nothing is looked up at startup.
//!   Each friend's next allowed lookup and its run of empty lookups are kept on disk, so a
//!   restart resumes the wait: [`PROBE_BASE_COOLDOWN_MS`] (six locator lifetimes) after a
//!   lookup, doubling with each empty one up to [`PROBE_MAX_COOLDOWN_MS`], and at most
//!   [`MAX_PROBES_PER_WINDOW`] lookups an hour across all friends.
//!
//! The restoring side ([`RendezvousHandler`]) admits a hint only with its friend's holder proof,
//! one candidate per friend account and at most [`MAX_RENDEZVOUS_HOLDERS`] of them, so no
//! outsider takes a read slot.
use super::*;
use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    codec::encode_canonical_body,
    mailbox::MailboxOutcomeResponse,
    restore_locator::{
        RESTORE_LOCATOR_LIFETIME_MS, RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE, RecoveryHolderHint,
        RestoreLocatorBody, RestoreRendezvousGrant,
    },
    wire::{
        ContactState, ContentType, MailboxOperation, MailboxOutcome, PayloadClass, WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, RestoreRendezvousSecrets};
use hub_net::{
    EndpointMode, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint,
    IrohEndpointAddr, MailboxPeer, MailboxProtocolHandler, MailboxProtocolRequest,
    MailboxProtocolResponse, MailboxProtocolService, MailboxProtocolServiceError,
    ProtocolAcceptError, ProtocolLimits, read_wire_body,
    short_code_registry::{
        PkarrShortCodeRegistry, ShortCodeRegistry, ShortCodeRegistryError, restore_locator_record,
    },
    write_wire_body,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use tokio::{
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

/// The routes a restore locator or holder hint names. Privacy mode (relays
/// only) names no IP address.
pub(crate) fn route_hints(
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
    hints_from_addr(&endpoint.addr(), mode)
}

/// [`route_hints`] of the address `addr`: at most one IP address, none in relay-only mode, and
/// at most one relay.
fn hints_from_addr(
    addr: &IrohEndpointAddr,
    mode: EndpointMode,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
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

/// The registry restore locators go through: the one the app chose
/// (`crate::ShortCodes::use_registry`, a test's or a host's), else the build's pkarr relays
/// unless the endpoint is local-only.
pub(crate) fn locator_registry(
    app: &crate::HubApp,
    endpoint: &IrohEndpoint,
    mode: EndpointMode,
) -> Option<Arc<dyn ShortCodeRegistry>> {
    if let Some(registry) = app.short_codes().chosen_registry() {
        return Some(registry);
    }
    if mode == EndpointMode::LocalOnly {
        return None;
    }
    PkarrShortCodeRegistry::new(endpoint)
        .ok()
        .map(|registry| Arc::new(registry) as Arc<dyn ShortCodeRegistry>)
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

/// The friend accounts one restore attempt takes candidates from.
pub(crate) const MAX_RENDEZVOUS_HOLDERS: usize = 64;

/// The restoring device's side of the rendezvous: admits a friend's hint as a history-read
/// candidate only when the hint carries that friend's holder proof for this restore.
#[derive(Clone, Debug)]
pub(crate) struct RendezvousHandler {
    account: AccountId,
    nonce: [u8; 32],
    claimant: IrohEndpointId,
    secrets: Arc<RestoreRendezvousSecrets>,
    candidates: mpsc::Sender<IrohEndpointAddr>,
    /// The friend accounts this attempt already queued a candidate of.
    holders: Arc<Mutex<BTreeSet<AccountId>>>,
}

impl RendezvousHandler {
    /// The handler of the restore of `secrets`' account at `claimant` under `nonce`, and the
    /// queue its admitted candidates arrive on. The queue holds every admissible holder, so an
    /// admitted friend is never dropped for want of room.
    pub(crate) fn new(
        nonce: [u8; 32],
        claimant: IrohEndpointId,
        secrets: Arc<RestoreRendezvousSecrets>,
    ) -> (Self, mpsc::Receiver<IrohEndpointAddr>) {
        let (candidates, receiver) = mpsc::channel(MAX_RENDEZVOUS_HOLDERS);
        (
            Self {
                account: secrets.account_id(),
                nonce,
                claimant,
                secrets,
                candidates,
                holders: Arc::default(),
            },
            receiver,
        )
    }

    fn holders_full(&self) -> bool {
        self.holders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
            >= MAX_RENDEZVOUS_HOLDERS
    }

    /// Queues the candidate `hint`, received from the authenticated endpoint `source`, names.
    /// Refused unless it is unexpired, for this account and nonce, sent by its own holder
    /// endpoint, proven with its holder account's secret, and the first of that account.
    fn admit(
        &self,
        hint: &RecoveryHolderHint,
        source: IrohEndpointId,
        now_ms: u64,
    ) -> Result<IrohEndpointAddr, &'static str> {
        hint.validate_at(now_ms)
            .map_err(|_| "restore hint expired")?;
        if hint.recovered_account_id != self.account
            || hint.restore_nonce != self.nonce
            || hint.holder_endpoint_id != source
        {
            return Err("restore hint binding");
        }
        if !self.secrets.verify_holder_hint(hint, self.claimant) {
            return Err("restore hint proof");
        }
        let destination = hub_net::endpoint_addr_from_hints(
            hint.holder_endpoint_id,
            &hint.direct_addresses,
            &hint.relay_urls,
        )
        .map_err(|_| "restore hint route")?;
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        if holders.contains(&hint.holder_account_id) {
            return Err("restore hint holder already queued");
        }
        if holders.len() >= MAX_RENDEZVOUS_HOLDERS {
            return Err("restore hint holder limit");
        }
        self.candidates
            .try_send(destination.clone())
            .map_err(|_| "restore hint queue closed")?;
        holders.insert(hint.holder_account_id);
        Ok(destination)
    }
}

impl HubProtocolHandler for RendezvousHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let refuse =
            |reason: &'static str| ProtocolAcceptError::from_err(std::io::Error::other(reason));
        let source = IrohEndpointId::from_bytes(*connection.remote_id().as_bytes());
        if self.holders_full() {
            return Err(refuse("restore hint holder limit"));
        }
        let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
        let mut stream = connection
            .accept_bi()
            .await
            .map_err(|_| refuse("restore hint stream"))?;
        let hint: RecoveryHolderHint = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
            .await
            .map_err(|_| refuse("restore hint frame"))?;
        stream
            .require_request_end(limits.frame_read_timeout)
            .await
            .map_err(|_| refuse("restore hint end"))?;
        self.admit(&hint, source, unix_now_ms_saturating())
            .map_err(refuse)?;
        stream
            .finish_response(limits.frame_write_timeout)
            .await
            .map_err(|_| refuse("restore hint finish"))?;
        Ok(())
    }
}

/// The hint `grant`'s holder sends the restore `locator` names, from `holder_endpoint` at
/// `routes`, proven with the grant's holder secret.
pub(crate) fn holder_hint(
    grant: &RestoreRendezvousGrant,
    locator: &RestoreLocatorBody,
    holder_endpoint: IrohEndpointId,
    routes: (
        hub_core::manifest::DirectAddresses,
        hub_core::manifest::RelayUrls,
    ),
) -> RecoveryHolderHint {
    let (direct_addresses, relay_urls) = routes;
    let mut hint = RecoveryHolderHint {
        version: WireVersion::new(),
        recovered_account_id: grant.owner,
        holder_account_id: grant.holder,
        restore_nonce: locator.nonce,
        holder_endpoint_id: holder_endpoint,
        expires_at_ms: locator.expires_at_ms,
        direct_addresses,
        relay_urls,
        holder_proof: [0; 32],
    };
    hint.holder_proof =
        hub_crypto::restore_holder_proof(grant, &hint, locator.claimant_endpoint_id);
    hint
}

/// The first wait after a lookup of one friend's locator: six locator lifetimes.
pub(crate) const PROBE_BASE_COOLDOWN_MS: u64 = 6 * RESTORE_LOCATOR_LIFETIME_MS;
/// The longest wait between two lookups of one friend's locator.
pub(crate) const PROBE_MAX_COOLDOWN_MS: u64 = 6 * 60 * 60 * 1_000;
/// Empty lookups past this no longer lengthen the wait.
const MAX_COUNTED_MISSES: u8 = 4;
/// The rolling window the lookup budget counts in.
const PROBE_WINDOW_MS: u64 = 60 * 60 * 1_000;
/// Lookups in one window, whichever friends they are for.
pub(crate) const MAX_PROBES_PER_WINDOW: u32 = 32;
/// Friends whose wait is kept; the one ending first is forgotten first.
const MAX_REMEMBERED_PROBES: usize = 256;
const MAX_ACTIVE_PROBES: usize = 4;
const MAX_QUEUED_PROBES: usize = 128;
const PROBES_FILE: &str = "friend-recovery-probes.bin";
const STAGED_PROBES_FILE: &str = "friend-recovery-probes.bin.tmp";
/// Version 2 adds each friend's run of empty lookups; a version 1 file reads as empty.
const PROBES_MAGIC: &[u8; 8] = b"HUBFRP2\0";
const PROBE_ENTRY_BYTES: usize = 32 + 8 + 1;
const MAX_PROBES_FILE_BYTES: usize = PROBES_MAGIC.len() + MAX_REMEMBERED_PROBES * PROBE_ENTRY_BYTES;

/// The wait after a lookup that follows `misses` empty ones.
fn probe_cooldown(misses: u8) -> u64 {
    PROBE_BASE_COOLDOWN_MS
        .saturating_mul(1 << misses.min(MAX_COUNTED_MISSES))
        .min(PROBE_MAX_COOLDOWN_MS)
}

/// One friend's lookup state: when it may be looked up again, and how many lookups in a row
/// found no live locator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProbeEntry {
    until_ms: u64,
    misses: u8,
}

/// Every friend's lookup state and the window's lookup budget. The friends' states are kept on
/// disk: a restart never makes a friend's lookup due early, nor forgets its backoff.
#[derive(Debug, Default, PartialEq, Eq)]
struct ProbeSchedule {
    entries: BTreeMap<AccountId, ProbeEntry>,
    window_start_ms: u64,
    window_probes: u32,
}

impl ProbeSchedule {
    /// Admits one lookup of `peer` at `now_ms` and starts its wait; refused while that wait or
    /// the window's budget runs.
    fn admit(&mut self, peer: AccountId, now_ms: u64) -> bool {
        let misses = match self.entries.get(&peer) {
            Some(entry) if entry.until_ms > now_ms => return false,
            Some(entry) => entry.misses,
            None => 0,
        };
        if now_ms < self.window_start_ms || now_ms - self.window_start_ms >= PROBE_WINDOW_MS {
            self.window_start_ms = now_ms;
            self.window_probes = 0;
        }
        if self.window_probes >= MAX_PROBES_PER_WINDOW {
            return false;
        }
        self.window_probes += 1;
        if !self.entries.contains_key(&peer)
            && self.entries.len() >= MAX_REMEMBERED_PROBES
            && let Some(first) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.until_ms)
                .map(|(peer, _)| *peer)
        {
            self.entries.remove(&first);
        }
        self.entries.insert(
            peer,
            ProbeEntry {
                until_ms: now_ms.saturating_add(probe_cooldown(misses)),
                misses,
            },
        );
        true
    }

    /// Records what the lookup of `peer` found: a live locator resets its backoff, anything
    /// else lengthens the next wait.
    fn record(&mut self, peer: AccountId, found: bool) {
        if let Some(entry) = self.entries.get_mut(&peer) {
            entry.misses = if found {
                0
            } else {
                entry.misses.saturating_add(1).min(MAX_COUNTED_MISSES)
            };
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut encoded =
            Vec::with_capacity(PROBES_MAGIC.len() + self.entries.len() * PROBE_ENTRY_BYTES);
        encoded.extend_from_slice(PROBES_MAGIC);
        for (peer, entry) in &self.entries {
            encoded.extend_from_slice(peer.as_bytes());
            encoded.extend_from_slice(&entry.until_ms.to_be_bytes());
            encoded.push(entry.misses);
        }
        encoded
    }

    /// Anything unreadable is an empty schedule: at worst a friend is looked up once more. A
    /// wait never ends later than a full one from `now_ms`, so a clock set back cannot stretch
    /// it.
    fn decode(bytes: &[u8], now_ms: u64) -> Self {
        let Some(entries) = bytes.strip_prefix(PROBES_MAGIC.as_slice()) else {
            return Self::default();
        };
        if bytes.len() > MAX_PROBES_FILE_BYTES || !entries.len().is_multiple_of(PROBE_ENTRY_BYTES) {
            return Self::default();
        }
        let entries = entries
            .chunks_exact(PROBE_ENTRY_BYTES)
            .filter_map(|entry| {
                let peer = AccountId::from_bytes(entry[..32].try_into().ok()?);
                let until_ms = u64::from_be_bytes(entry[32..40].try_into().ok()?);
                let misses = entry[40].min(MAX_COUNTED_MISSES);
                let latest = now_ms.saturating_add(probe_cooldown(misses));
                Some((
                    peer,
                    ProbeEntry {
                        until_ms: until_ms.min(latest),
                        misses,
                    },
                ))
            })
            .collect();
        Self {
            entries,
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
    /// states, never a torn file.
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

/// Whether `peer` is an accepted, unblocked contact of `local`.
fn is_accepted_friend(app: &crate::HubApp, local: AccountId, peer: AccountId) -> bool {
    app.current_account_view(local).is_ok_and(|view| {
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == peer && contact.state == ContactState::ACCEPTED)
    }) && app
        .account_block(local, peer)
        .is_ok_and(|block| block.is_none())
}

/// The grant `peer` gave `local`, while `peer` is an accepted, unblocked contact.
fn probe_grant(
    app: &crate::HubApp,
    local: AccountId,
    peer: AccountId,
) -> Option<RestoreRendezvousGrant> {
    let grant = app.store().restore_rendezvous_grant(local, peer).ok()??;
    is_accepted_friend(app, local, peer).then_some(grant)
}

/// Looks up the restore locator `grant` lets this device find and, when one is live, tells the
/// restoring device where this holder answers. `Ok(false)`: no restore runs.
pub(crate) async fn probe(
    registry: Arc<dyn ShortCodeRegistry>,
    endpoint: IrohEndpoint,
    mode: EndpointMode,
    grant: RestoreRendezvousGrant,
) -> Result<bool, ShortCodeRegistryError> {
    let Some(packet) = registry.resolve_packet(&grant.locator_key).await? else {
        return Ok(false);
    };
    let record = restore_locator_record(&packet, &grant.locator_key)?;
    let locator = hub_crypto::open_restore_locator(&grant, &record.sealed)
        .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    if locator.issued_at_ms != record.issued_at_ms {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    if locator.validate_at(unix_now_ms_saturating()).is_err() {
        return Ok(false);
    }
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
    let hint = holder_hint(
        &grant,
        &locator,
        IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        route_hints(&endpoint, mode),
    );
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

/// What one [`hand_out_grants`] pass did.
#[derive(Debug)]
pub(crate) enum GrantPass {
    /// The grants it queued, one per contact due one; none when every contact holds one.
    Queued(Vec<hub_store::OutboxDelivery>),
    /// A contact is due a grant, and the secrets need the account root.
    NeedsRoot,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum GrantPassError {
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    Authority(#[from] crate::ManifestAuthorityError),
    #[error("a restore rendezvous grant did not encode")]
    Encoding,
}

/// Queues `secrets`' grant, signed by `device`, for every accepted, unblocked contact of
/// `local` not yet sent one under the current locator key, and forgets the rows of contacts no
/// longer accepted (see the module doc). Without `secrets`, it only says whether one is due.
pub(crate) fn hand_out_grants(
    app: &crate::HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    secrets: Option<&RestoreRendezvousSecrets>,
    now_ms: u64,
) -> Result<GrantPass, GrantPassError> {
    let view = app.current_account_view(local)?;
    let accepted = view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect::<BTreeSet<_>>();
    let sent = app.store().restore_rendezvous_grants_sent()?;
    let stale = sent
        .keys()
        .filter(|peer| !accepted.contains(peer))
        .copied()
        .collect::<Vec<_>>();
    if !stale.is_empty() {
        app.store().forget_restore_rendezvous_grants_sent(&stale)?;
    }
    // Only a contact due a grant costs a block lookup: a pass with nothing due reads the view
    // and the sent rows alone.
    let current_key = secrets.map(RestoreRendezvousSecrets::locator_key);
    let mut due = Vec::new();
    for peer in accepted {
        let is_due = match (sent.get(&peer), current_key) {
            (None, _) => true,
            (Some(sent_key), Some(current_key)) => *sent_key != current_key,
            (Some(_), None) => false,
        };
        if is_due && app.account_block(local, peer)?.is_none() {
            due.push(peer);
        }
    }
    if due.is_empty() {
        return Ok(GrantPass::Queued(Vec::new()));
    }
    let Some(secrets) = secrets else {
        return Ok(GrantPass::NeedsRoot);
    };
    let authority = app.current_manifest_authority(local)?;
    let content_type = ContentType::new(RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE.to_owned())
        .map_err(|_| GrantPassError::Encoding)?;
    let mut queued = Vec::new();
    for peer in due {
        let Ok(grant) = secrets.grant_for(peer) else {
            continue;
        };
        let payload = zeroize::Zeroizing::new(
            encode_canonical_body(&grant).map_err(|_| GrantPassError::Encoding)?,
        );
        match app.friend_packet_authoring().enqueue_with_payload_class(
            device,
            authority.clone(),
            peer,
            content_type.clone(),
            PayloadClass::INLINE,
            &payload,
            now_ms,
            &mut OsEntropy,
        ) {
            Ok(delivery) => {
                app.store()
                    .record_restore_rendezvous_grant_sent(peer, secrets.locator_key())?;
                app.signal_delivery_retry(local, peer);
                queued.push(delivery);
            }
            Err(error) => {
                tracing::debug!(?error, "restore rendezvous grant did not queue");
            }
        }
    }
    Ok(GrantPass::Queued(queued))
}

/// The account root, for deriving the grant secrets: the one the app password opened, else the
/// platform-protected one. `None` on a device without the root, or one whose root waits for
/// its password.
async fn open_root_for_grants(
    app: &crate::HubApp,
    local: AccountId,
) -> Option<hub_crypto::RootVaultSession> {
    if let Ok(Some(root)) = app.app_password_open_root(local) {
        return Some(root);
    }
    let key = hub_store::VaultKey::new(local, VaultRecordKind::Root);
    let record = app.store().vault().load(key).ok()?;
    if record.protector_kind() == VaultProtectorKind::PasswordArgon2id {
        return None;
    }
    let root = app
        .store()
        .vault()
        .unlock_root_platform_user(key)
        .await
        .ok()?;
    (root.root().account_id() == local).then_some(root)
}

/// How long a failed root opening waits before the next.
const ROOT_RETRY: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// The grant half's session state: the derived secrets once the root opened.
#[derive(Default)]
struct GrantSession {
    secrets: Option<RestoreRendezvousSecrets>,
    root_retry_at: Option<tokio::time::Instant>,
}

impl GrantSession {
    async fn pass(&mut self, app: &crate::HubApp, device: &DeviceKeyBundle, local: AccountId) {
        let now_ms = unix_now_ms_saturating();
        match hand_out_grants(app, device, local, self.secrets.as_ref(), now_ms) {
            Ok(GrantPass::Queued(queued)) => {
                if !queued.is_empty() {
                    tracing::debug!(count = queued.len(), "restore rendezvous grants queued");
                }
            }
            Ok(GrantPass::NeedsRoot) => {
                if self
                    .root_retry_at
                    .is_some_and(|at| tokio::time::Instant::now() < at)
                {
                    return;
                }
                let Some(root) = open_root_for_grants(app, local).await else {
                    self.root_retry_at = Some(tokio::time::Instant::now() + ROOT_RETRY);
                    return;
                };
                let derived = root.restore_rendezvous();
                root.lock();
                let Ok(secrets) = derived else {
                    self.root_retry_at = Some(tokio::time::Instant::now() + ROOT_RETRY);
                    return;
                };
                let secrets = self.secrets.insert(secrets);
                if let Err(error) = hand_out_grants(app, device, local, Some(secrets), now_ms) {
                    tracing::debug!(?error, "restore rendezvous grants did not go out");
                }
            }
            Err(error) => tracing::debug!(?error, "restore rendezvous grants did not go out"),
        }
    }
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
        device: Arc<DeviceKeyBundle>,
    ) -> Self {
        let cancel = CancellationToken::new();
        let mut receiver = app.friend_recovery_hints.sender.subscribe();
        let mut invalidations = app.subscribe_state_invalidations();
        let weak = Arc::downgrade(app);
        let data_dir = app.store().data_dir().to_path_buf();
        let registry = locator_registry(app, &endpoint, mode);
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let mut grants = GrantSession::default();
            if let Some(app) = weak.upgrade() {
                tokio::select! {
                    _ = token.cancelled() => return,
                    () = grants.pass(&app, &device, local) => {}
                }
            }
            let mut schedule = ProbeSchedule::load(&data_dir, unix_now_ms_saturating());
            let mut queued = BTreeMap::<AccountId, RestoreRendezvousGrant>::new();
            let mut active = JoinSet::new();
            loop {
                while active.len() < MAX_ACTIVE_PROBES {
                    let Some((peer, grant)) = queued.pop_first() else {
                        break;
                    };
                    let Some(registry) = registry.as_ref() else {
                        continue;
                    };
                    if !schedule.admit(peer, unix_now_ms_saturating()) {
                        continue;
                    }
                    if let Err(error) = schedule.store(&data_dir) {
                        tracing::debug!(?error, "friend restore lookup waits were not saved");
                    }
                    let lookup = probe(Arc::clone(registry), endpoint.clone(), mode, grant);
                    active.spawn(async move { (peer, lookup.await) });
                }
                tokio::select! {
                    _ = token.cancelled() => break,
                    invalidation = invalidations.recv() => match invalidation {
                        Ok(invalidation)
                            if invalidation.account_id != local
                                || !invalidation.scopes.as_slice().contains(
                                    &crate::StateInvalidationScope::AccountProjection,
                                ) => {}
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            let Some(app) = weak.upgrade() else {
                                break;
                            };
                            // A root opening may wait on the platform keystore; a shutdown
                            // does not.
                            tokio::select! {
                                _ = token.cancelled() => break,
                                () = grants.pass(&app, &device, local) => {}
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    event = receiver.recv() => match event {
                        Ok((account, peer)) if account == local => {
                            let Some(app) = weak.upgrade() else {
                                break;
                            };
                            if queued.len() < MAX_QUEUED_PROBES
                                && let Some(grant) = probe_grant(&app, local, peer)
                            {
                                queued.insert(peer, grant);
                            }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    Some(result) = active.join_next(), if !active.is_empty() => {
                        if let Ok((peer, found)) = result {
                            if let Err(error) = &found {
                                tracing::debug!(?error, "friend restore locator lookup failed");
                            }
                            schedule.record(peer, matches!(found, Ok(true)));
                            if let Err(error) = schedule.store(&data_dir) {
                                tracing::debug!(?error, "friend restore lookup waits were not saved");
                            }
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
#[path = "friends_tests.rs"]
mod tests;
