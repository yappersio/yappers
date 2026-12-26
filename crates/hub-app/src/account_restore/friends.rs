//! Friend-assisted restore (P-ACCOUNT-BACKUP, "Restore locators", where the design and its
//! limits are written down; wire shapes in `hub_core::restore_locator`, secrets in
//! `hub_crypto::restore_rendezvous`).
//!
//! [`FriendRecoveryDiscovery`] runs beside the account network and does two things:
//!
//! - Grants. A device that holds the account root hands each accepted, unblocked contact this
//!   account's restore rendezvous grant, signed by the root, through the friend packet lane,
//!   whose outbox retry and mailbox copy carry it to a friend that is offline ([`GrantIssuer`]).
//!   The grants due are signed at the network's start: with the root the app password already
//!   opened, or, on a device whose root the OS keystore seals, with the root opened for them
//!   alone and only while one is due ([`GrantIssuer::due`]); a password-sealed root is never
//!   opened there (the password entry signs them), and nothing opens the root in the
//!   background. The store records the locator key
//!   each contact was sent, so a grant goes once per friendship and again only after the contact
//!   is forgotten and accepted anew. A grant this account holds goes once its owner is no longer
//!   an accepted, unblocked contact ([`prune_held_grants`]).
//! - Lookups. A friend's restore locator is looked up only with the grant that friend gave,
//!   under the key the grant names, which no relay can link to the friend's account, and on:
//!   a failed delivery to that accepted friend (a failed route, or a direct send its devices did
//!   not answer: a restored friend's old device never answers again, though its mailbox copy
//!   goes); a request from a friend that is already an
//!   accepted contact (`HubApp::signal_friend_recovery_probe_now`, which skips the friend's
//!   wait: it is how a restored friend shows up); and once per network start for up to
//!   [`MAX_STARTUP_PROBES`] held grants, spread over [`STARTUP_PROBE_DELAY`] and never counted as
//!   empty (#32). Each lookup waits a random [`PROBE_DELAY`] first, starts at least
//!   [`LOOKUP_SPACING`] after the one before (the pkarr relays limit reads per address) and is
//!   bounded by [`PROBE_TIMEOUT`]. Each friend's next allowed lookup and its run of empty
//!   lookups are kept on disk, so a restart resumes the wait: [`PROBE_BASE_COOLDOWN_MS`] (six
//!   locator lifetimes) after a lookup, doubling with each empty one up to
//!   [`PROBE_MAX_COOLDOWN_MS`], and at most [`probes_per_window`] lookups an hour across all
//!   friends: [`MIN_PROBES_PER_WINDOW`], or one per four friends for a larger circle, up to
//!   [`MAX_PROBES_PER_WINDOW`], the most [`LOOKUP_SPACING`] lets start in an hour (720). The
//!   pkarr relays' politeness stays per lookup, whatever the budget; a device with 3,000
//!   friends looks 720 of them up in an hour instead of 32. A lookup
//!   that finds a live locator whose restoring device does not take the hint (it restarts, or
//!   its network is still coming up) looks again [`UNDELIVERED_RETRY_DELAY`] later, up to
//!   [`MAX_UNDELIVERED_RETRIES`] times, past the wait.
//!
//! The restoring side ([`RendezvousHandler`]) admits a hint only with its friend's holder proof,
//! one candidate per friend account and at most [`MAX_RENDEZVOUS_HOLDERS`] of them (a full friend
//! list), so no outsider takes a read slot and no friend is turned away.
use super::*;
use hub_core::time::unix_now_ms_saturating;
use hub_core::{
    codec::encode_canonical_body,
    restore_locator::{
        RESTORE_LOCATOR_LIFETIME_MS, RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE, RecoveryHolderHint,
        RestoreLocatorBody, RestoreRendezvousGrant, SignedRestoreRendezvousGrant,
        restore_locator_is_over,
    },
    wire::{ContactState, ContentType, PayloadClass, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy, RestoreRendezvousSecrets};
use hub_net::{
    EndpointMode, HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint,
    IrohEndpointAddr, ProtocolAcceptError, ProtocolLimits, read_wire_body,
    short_code_registry::{
        PkarrShortCodeRegistry, ShortCodeRegistry, ShortCodeRegistryError, restore_locator_record,
    },
    write_wire_body,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use tokio::{
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

/// [`dialable_remote`] for this app's restore or backup dial: privacy mode comes from the
/// running endpoint, and only relays the user chose are kept.
pub(crate) fn dialable_candidate(
    app: &crate::HubApp,
    endpoint: &IrohEndpoint,
    remote: IrohEndpointAddr,
) -> Option<IrohEndpointAddr> {
    dialable_remote(remote, endpoint.id(), super::spaces::privacy(app))
}

/// A remote address a restore or backup dial may use. Outside privacy mode the friend's hint is
/// used as given, including an id-only address that goes through pkarr discovery. In privacy
/// mode an id-only address is still allowed (a relay/discovery dial needs no direct hint), while
/// public direct addresses and relays the user did not choose are removed; private/LAN addresses
/// stay. `None` only when a privacy-mode hint had addresses and none survived.
pub(crate) fn dialable_remote(
    remote: IrohEndpointAddr,
    local: iroh::EndpointId,
    privacy: bool,
) -> Option<IrohEndpointAddr> {
    if !privacy || remote.is_empty() {
        return Some(remote);
    }
    let mut kept = IrohEndpointAddr::new(remote.id);
    for relay in remote
        .relay_urls()
        .filter(|relay| hub_net::is_chosen_relay(local, relay))
    {
        kept = kept.with_relay_url(relay.clone());
    }
    for ip in remote.ip_addrs().filter(|socket| is_lan(socket.ip())) {
        kept = kept.with_ip_addr(*ip);
    }
    (!kept.is_empty()).then_some(kept)
}

/// A private, loopback or link-local address: the direct addresses privacy mode may use.
fn is_lan(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        std::net::IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            ip.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// The routes a restore locator or holder hint names: those of `endpoint`'s shareable
/// address ([`hub_net::shareable_addr`]), so privacy mode names no IP address.
pub(crate) fn route_hints(
    endpoint: &IrohEndpoint,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
    hints_from_addr(&hub_net::shareable_addr(endpoint))
}

/// [`route_hints`] of the address `addr`: at most one IP address and at most one relay.
fn hints_from_addr(
    addr: &IrohEndpointAddr,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
    let mut ips = addr
        .ip_addrs()
        .map(|address| address.to_string())
        .collect::<Vec<_>>();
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

/// Why a friend's locator is looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeCause {
    FailedDelivery,
    /// Evidence that the friend restores: its wait is skipped.
    Restoring,
    Startup,
    /// #59: the periodic look at the locators of the friends whose backup this device holds,
    /// so a friend restoring while this device runs gets its copy offered within minutes.
    Watch,
}

impl ProbeCause {
    /// Startup and watch lookups leave the friend's wait and backoff as they were.
    fn keeps_wait(self) -> bool {
        matches!(self, Self::Startup | Self::Watch)
    }
}

pub(crate) struct FriendRecoveryHints {
    sender: broadcast::Sender<(AccountId, AccountId, ProbeCause)>,
}
impl Default for FriendRecoveryHints {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(64);
        Self { sender }
    }
}
impl crate::HubApp {
    pub(crate) fn signal_friend_recovery_probe(&self, local: AccountId, peer: AccountId) {
        let _ = self
            .friend_recovery_hints
            .sender
            .send((local, peer, ProbeCause::FailedDelivery));
    }

    /// `peer`, already an accepted contact of `local`, sent a friend request: it most likely
    /// restored from its recovery words, so its locator is looked up soon, past its wait.
    pub fn signal_friend_recovery_probe_now(&self, local: AccountId, peer: AccountId) {
        let _ = self
            .friend_recovery_hints
            .sender
            .send((local, peer, ProbeCause::Restoring));
    }
}

mod history;
pub(crate) use history::history_handler;

/// The friend accounts one restore attempt takes candidates from: every friend it can have. Only
/// a hint with a valid holder proof, which only a friend this account granted can make, takes one.
pub(crate) const MAX_RENDEZVOUS_HOLDERS: usize = hub_core::limits::MAX_RELATIONSHIP_PEERS;

/// The restoring device's side of the rendezvous: admits a friend's hint as a history-read
/// candidate only when the hint carries that friend's holder proof for this restore.
#[derive(Clone, Debug)]
pub(crate) struct RendezvousHandler {
    account: AccountId,
    nonce: [u8; 32],
    claimant: IrohEndpointId,
    secrets: Arc<RestoreRendezvousSecrets>,
    candidates: mpsc::Sender<(IrohEndpointAddr, AccountId)>,
    /// The friend accounts this attempt already queued a candidate of, with the newest address
    /// each answered from. One active candidate per holder; a later hint updates this map.
    holders: Arc<Mutex<BTreeMap<AccountId, HolderRoute>>>,
    /// RT-2: the seal generation this restore's locator went out at
    /// ([`super::runtime::publish_locator`]); a hint of a grant below it is refused.
    sealed: Arc<std::sync::atomic::AtomicU32>,
    /// RT-12: the newest backup version an admitted hint's grant named.
    newest_backup: Arc<Mutex<Option<hub_core::account_backup::AccountBackupVersion>>>,
}

/// One friend's queued candidate: the newest proved address and whether a hint newer than the
/// address the search took for its dial has arrived since.
#[derive(Clone, Debug)]
struct HolderRoute {
    address: IrohEndpointAddr,
    updated: bool,
}

/// [`RendezvousHandler::admit`]'s refusal of a holder whose earlier hint is already queued.
const HOLDER_ALREADY_QUEUED: &str = "restore hint holder already queued";

impl RendezvousHandler {
    /// The handler of the restore of `secrets`' account at `claimant` under `nonce`, and the
    /// queue its admitted candidates arrive on. The queue holds every admissible holder, so an
    /// admitted friend is never dropped for want of room.
    pub(crate) fn new(
        nonce: [u8; 32],
        claimant: IrohEndpointId,
        secrets: Arc<RestoreRendezvousSecrets>,
    ) -> (Self, mpsc::Receiver<(IrohEndpointAddr, AccountId)>) {
        let (candidates, receiver) = mpsc::channel(MAX_RENDEZVOUS_HOLDERS);
        (
            Self {
                account: secrets.account_id(),
                nonce,
                claimant,
                secrets,
                candidates,
                holders: Arc::default(),
                sealed: Arc::default(),
                newest_backup: Arc::default(),
            },
            receiver,
        )
    }

    /// RT-2: the seal generation this restore's locator goes out at, which
    /// [`super::runtime::publish_locator`] sets before each publication.
    pub(crate) fn seal_gate(&self) -> &std::sync::atomic::AtomicU32 {
        &self.sealed
    }

    /// #2: admits `holder`'s next hint again: its retrieve kept nothing, so its device may
    /// have gone or the root was locked, and a later hint can still find the backup. A hint
    /// that arrived after the search took this candidate to dial is queued once with the newer
    /// address, so a sibling's fresh route is not lost with the failed dial.
    pub(crate) fn release(&self, holder: AccountId) {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(mut route) = holders.remove(&holder) else {
            return;
        };
        if route.updated
            && self
                .candidates
                .try_send((route.address.clone(), holder))
                .is_ok()
        {
            route.updated = false;
            holders.insert(holder, route);
        }
    }

    /// The newest address `holder` proved, for a candidate the search is about to dial. Taking
    /// it marks the current address as dialed, so only a hint newer than this is re-queued.
    pub(crate) fn current(&self, holder: AccountId) -> Option<IrohEndpointAddr> {
        self.holders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(&holder)
            .map(|route| {
                route.updated = false;
                route.address.clone()
            })
    }

    /// RT-12: the newest backup version any hint proven so far named; the restore raises its
    /// anchor to it for each candidate it takes.
    pub(crate) fn newest_backup(&self) -> Option<hub_core::account_backup::AccountBackupVersion> {
        *self
            .newest_backup
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
        let sealed = self.sealed.load(std::sync::atomic::Ordering::SeqCst);
        if !self
            .secrets
            .verify_holder_hint(hint, self.claimant, now_ms, sealed)
        {
            return Err("restore hint proof");
        }
        // RT-12: the proof binds the anchor to the root-signed grant the holder answers under.
        if let Some(version) = hint.newest_backup {
            let mut newest = self
                .newest_backup
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *newest = (*newest).max(Some(version));
        }
        let destination = hub_net::endpoint_addr_from_hints(
            hint.holder_endpoint_id,
            &hint.direct_addresses,
            &hint.relay_urls,
        )
        .map_err(|_| "restore hint route")?;
        let claimant = iroh::EndpointId::from_bytes(self.claimant.as_bytes())
            .map_err(|_| "restore hint route")?;
        let destination = dialable_remote(
            destination,
            claimant,
            hub_net::runs_in_privacy_mode(claimant),
        )
        .ok_or("restore hint route")?;
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = holders.get_mut(&hint.holder_account_id) {
            if held.address == destination {
                return Err(HOLDER_ALREADY_QUEUED);
            }
            held.address = destination.clone();
            held.updated = true;
            return Ok(destination);
        }
        if holders.len() >= MAX_RENDEZVOUS_HOLDERS {
            return Err("restore hint holder limit");
        }
        self.candidates
            .try_send((destination.clone(), hint.holder_account_id))
            .map_err(|_| "restore hint queue closed")?;
        holders.insert(
            hint.holder_account_id,
            HolderRoute {
                address: destination.clone(),
                updated: false,
            },
        );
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
        match self.admit(&hint, source, unix_now_ms_saturating()) {
            // The holder's earlier hint is queued: this one is taken too.
            Ok(_) | Err(HOLDER_ALREADY_QUEUED) => {}
            Err(reason) => {
                // A refused hint resets the answer: a stream dropped unanswered finishes, which
                // the holder would read as taken, and a holder that hinted at an older locator
                // of a restore that restarted would never look again (real network rank 35).
                let _ = stream.send_mut().reset(1_u8.into());
                tracing::info!(reason, "restore: refused a friend's hint");
                return Err(refuse(reason));
            }
        }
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
        ext: Default::default(),
        version: WireVersion::new(),
        recovered_account_id: grant.owner,
        holder_account_id: grant.holder,
        restore_nonce: locator.nonce,
        grant_expires_at_ms: grant.expires_at_ms,
        grant_generation: grant.generation,
        newest_backup: grant.newest_backup,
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
/// The least lookups in one window, whichever friends they are for.
pub(crate) const MIN_PROBES_PER_WINDOW: u32 = 32;
/// Friends whose wait is kept; the one ending first is forgotten first.
const MAX_REMEMBERED_PROBES: usize = 4_096;
const MAX_ACTIVE_PROBES: usize = 4;
const MAX_QUEUED_PROBES: usize = 1_024;
const PROBES_FILE: &str = "friend-recovery-probes.bin";
/// Version 2 adds each friend's run of empty lookups; a version 1 file reads as empty.
const PROBES_MAGIC: &[u8; 8] = b"HUBFRP2\0";
const PROBE_ENTRY_BYTES: usize = 32 + 8 + 1;
const MAX_PROBES_FILE_BYTES: usize = PROBES_MAGIC.len() + MAX_REMEMBERED_PROBES * PROBE_ENTRY_BYTES;

/// The most lookups one window can start: one per [`LOOKUP_SPACING`] for an hour.
pub(crate) const MAX_PROBES_PER_WINDOW: u32 =
    (PROBE_WINDOW_MS / (LOOKUP_SPACING.as_millis() as u64)) as u32;

/// Lookups in one window for a device with `friends` accepted friends: [`MIN_PROBES_PER_WINDOW`],
/// or one per four friends past that, at most [`MAX_PROBES_PER_WINDOW`] -- the rate
/// [`LOOKUP_SPACING`] allows anyway, so the budget never promises more than the spacing gives.
pub(crate) fn probes_per_window(friends: usize) -> u32 {
    u32::try_from(friends.div_ceil(4))
        .unwrap_or(u32::MAX)
        .clamp(MIN_PROBES_PER_WINDOW, MAX_PROBES_PER_WINDOW)
}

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
    /// Admits one lookup of `peer` at `now_ms` for `cause` and starts its wait; refused once the
    /// window's `budget` ([`probes_per_window`]) is spent, or while the friend's wait runs unless
    /// the friend restores. A startup lookup leaves the friend's wait as it was.
    fn admit(&mut self, peer: AccountId, now_ms: u64, cause: ProbeCause, budget: u32) -> bool {
        let misses = match self.entries.get(&peer) {
            Some(entry) if entry.until_ms > now_ms && cause == ProbeCause::FailedDelivery => {
                return false;
            }
            Some(entry) => entry.misses,
            None => 0,
        };
        if now_ms < self.window_start_ms || now_ms - self.window_start_ms >= PROBE_WINDOW_MS {
            self.window_start_ms = now_ms;
            self.window_probes = 0;
        }
        // The watch is bounded by its owners, its interval and the lookups' spacing, and a friend
        // that shows it is restoring waits for this device: neither may find the budget spent.
        if !matches!(cause, ProbeCause::Watch | ProbeCause::Restoring) {
            if self.window_probes >= budget {
                return false;
            }
            self.window_probes += 1;
        }
        if cause.keeps_wait() {
            return true;
        }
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
        let fits = std::fs::metadata(data_dir.join(PROBES_FILE))
            .is_ok_and(|metadata| metadata.len() <= MAX_PROBES_FILE_BYTES as u64 + 64);
        if !fits {
            return Self::default();
        }
        hub_store::data_key::read_document(data_dir, PROBES_FILE)
            .map_or_else(Self::default, |bytes| Self::decode(&bytes, now_ms))
    }

    /// Replaces the sealed file in one rename (ADR 0067): a crash leaves the old or the new
    /// states, never a torn file.
    fn store(&self, data_dir: &Path) -> std::io::Result<()> {
        hub_store::data_key::write_document(data_dir, PROBES_FILE, &self.encode())
    }
}

/// The accepted contacts of `local`, from its current view.
pub(crate) fn accepted_contacts(
    app: &crate::HubApp,
    local: AccountId,
) -> Option<BTreeSet<AccountId>> {
    let view = app.current_view(local).ok()?;
    Some(view.accepted_contacts().collect())
}

/// The grants due: the current seal generation, the expiry every grant of this pass carries,
/// and the accepted, unblocked contacts of `local` not yet sent a grant that lasts past the
/// renewal margin.
///
/// A contact that was sent a grant and is no longer an accepted, unblocked contact (an
/// unfriend or a block) revokes every grant at once: the account moves to the next seal
/// generation and every remaining friend is due a grant of it
/// ([`hub_store::Store::rotate_restore_seal_generation`]). A former friend's grant then opens
/// no locator a later restore seals, whatever its expiry.
fn due_holders(
    app: &crate::HubApp,
    local: AccountId,
    now_ms: u64,
) -> Option<(u32, u64, Vec<AccountId>)> {
    let accepted = accepted_contacts(app, local)?;
    let unblocked = |peer: &AccountId| {
        app.account_block(local, *peer)
            .is_ok_and(|block| block.is_none())
    };
    revoke_departed_holders(app, local)?;
    let sent = app.store().restore_rendezvous_grants_sent().ok()?;
    let generation = app.store().restore_seal_generation().ok()?;
    let renew_before = hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_RENEW_BEFORE_MS;
    let expires_at_ms =
        now_ms.saturating_add(hub_core::restore_locator::RESTORE_RENDEZVOUS_GRANT_LIFETIME_MS);
    Some((
        generation,
        expires_at_ms,
        accepted
            .into_iter()
            .filter(|peer| {
                sent.get(peer)
                    .is_none_or(|expiry| *expiry <= now_ms.saturating_add(renew_before))
            })
            .filter(unblocked)
            .collect(),
    ))
}

/// RT-2 (way D): when a contact that was sent a grant is no longer an accepted, unblocked
/// contact of `local` (an unfriend or a block, here or on a sibling), every grant is revoked
/// at once: the account moves to the next seal generation, which the parked record names as
/// soon as a device holding the locator key re-parks it ([`FriendRecoveryDiscovery`]), and
/// every remaining friend is owed a grant of it. Store work only; no root. A device that sent
/// no grant reads nothing more. `None` when the contacts cannot be read.
pub(crate) fn revoke_departed_holders(app: &crate::HubApp, local: AccountId) -> Option<()> {
    let sent = app.store().restore_rendezvous_grants_sent().ok()?;
    if sent.is_empty() {
        return Some(());
    }
    let accepted = accepted_contacts(app, local)?;
    let departed = sent.keys().any(|peer| {
        !accepted.contains(peer)
            || !app
                .account_block(local, *peer)
                .is_ok_and(|block| block.is_none())
    });
    if departed {
        let generation = app.store().rotate_restore_seal_generation().ok()?;
        tracing::info!(
            generation,
            "restore: a granted friend left; every grant is revoked and each remaining friend \
             gets a new one"
        );
        app.notify_account_state_changed(local);
    }
    Some(())
}

/// RT-2 (fix 5): a device restoring from the words never continues at the seal generation it
/// reads from the network: a removed friend may have put a stale one there, and a read may
/// fail. It moves to the first generation of the epoch after the one `read` (none read: the
/// first epoch) names, never lower than it holds, so
/// no grant issued before the restore -- a removed friend's included -- opens any locator it
/// seals later, and every friend is owed a grant of the new epoch.
pub(crate) fn continue_after_words_restore(app: &crate::HubApp, read: Option<u32>) {
    let _ = app
        .store()
        .raise_restore_seal_generation(epoch_after(read.unwrap_or(0)));
}

/// The first seal generation of the epoch after `generation`'s: where a words restore that
/// read `generation` continues ([`continue_after_words_restore`]).
pub(crate) fn epoch_after(generation: u32) -> u32 {
    use hub_core::restore_locator::{RESTORE_SEAL_GENERATIONS, restore_seal_epoch};
    restore_seal_epoch(generation)
        .saturating_add(1)
        .saturating_mul(RESTORE_SEAL_GENERATIONS)
}

/// Whether `peer` is an accepted, unblocked contact of `local`.
fn is_accepted_friend(app: &crate::HubApp, local: AccountId, peer: AccountId) -> bool {
    app.current_view(local).is_ok_and(|view| {
        view.contact(peer)
            .is_some_and(|contact| contact.state == ContactState::ACCEPTED)
    }) && app
        .account_block(local, peer)
        .is_ok_and(|block| block.is_none())
}

/// The grant `peer` gave `local`, opened on `device`, while `peer` is an accepted, unblocked
/// contact. The grant of an owner that no longer is goes.
fn probe_grant(
    app: &crate::HubApp,
    device: &DeviceKeyBundle,
    local: AccountId,
    peer: AccountId,
) -> Option<RestoreRendezvousGrant> {
    let sealed = app.store().restore_rendezvous_grant(local, peer).ok()??;
    if !is_accepted_friend(app, local, peer) {
        let _ = app.store().forget_restore_rendezvous_grant(peer);
        return None;
    }
    let grant = hub_crypto::open_rendezvous_grant(device, &sealed).ok()?;
    (grant.expires_at_ms > hub_core::time::unix_now_ms_saturating()).then_some(grant)
}

/// Forgets the held grants whose owners are no longer accepted, unblocked contacts of `local`
/// (an unfriend or a block). Runs at the network's start and on every account projection
/// change; a store holding no grant reads one table length.
pub(crate) fn prune_held_grants(app: &crate::HubApp, local: AccountId) {
    match app.store().restore_rendezvous_grants_held_count() {
        Ok(0) => return,
        Ok(_) => {}
        Err(error) => {
            tracing::debug!(?error, "held restore rendezvous grants were not read");
            return;
        }
    }
    let Some(accepted) = accepted_contacts(app, local) else {
        return;
    };
    if let Err(error) = app
        .store()
        .prune_restore_rendezvous_grants_held(local, &accepted)
    {
        tracing::debug!(?error, "held restore rendezvous grants were not pruned");
    }
}

/// How long one lookup may take, the hint and its one retry included.
pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// The pause before the one retry of a hint the restoring device did not take: it admits one
/// connection per source address at a time, and another friend's may hold it for a moment.
const HINT_RETRY_DELAY: Duration = Duration::from_secs(3);
/// The random wait before a lookup, uniform between these: a lookup does not follow the failed
/// delivery that prompted it closely enough for one operator that runs both the iroh relay and
/// the pkarr relay to join the two by their timing.
pub(crate) const PROBE_DELAY: (Duration, Duration) =
    (Duration::from_secs(5), Duration::from_secs(60));
/// The random wait before each startup lookup. Like a watch lookup it follows no delivery, so
/// it needs no long wait to hide a timing link; [`LOOKUP_SPACING`] and [`MAX_ACTIVE_PROBES`]
/// already keep the startup lookups from a burst. Its least wait gives a restore that began
/// with this start time to publish its locator first. A friend restoring while this device
/// starts finds its copy in seconds, not after a one-to-five-minute wait (real network, rank 9).
pub(crate) const STARTUP_PROBE_DELAY: (Duration, Duration) =
    (Duration::from_secs(5), Duration::from_secs(30));
/// The least time between the starts of two lookups: one HTTP GET each to the pkarr relays.
pub(crate) const LOOKUP_SPACING: Duration = Duration::from_secs(5);
/// The most held grants a network start looks up.
pub(crate) const MAX_STARTUP_PROBES: usize = 16;
/// How often a running device of the owner republishes its parked locator record.
const PARKED_REPUBLISH_EVERY: Duration = Duration::from_secs(60 * 60);
/// #59: how often the locators of the friends whose backup this device holds are looked at.
pub(crate) const WATCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// The random wait before a watch lookup: not tied to any event, so a short one.
pub(crate) const WATCH_PROBE_DELAY: (Duration, Duration) =
    (Duration::ZERO, Duration::from_secs(30));

/// How long after a [`ProbeOutcome::Undelivered`] lookup the friend is looked up again. A
/// restoring device that restarts answers again within seconds, though its first connections
/// may take tens of seconds over a relay (real network, rank 35).
pub(crate) const UNDELIVERED_RETRY_DELAY: Duration = Duration::from_secs(20);
/// The most lookups again after undelivered hints in a row: past them the lookup counts as
/// empty and the friend's wait runs as after any other.
pub(crate) const MAX_UNDELIVERED_RETRIES: u8 = 3;

/// When lookups run: after a random wait in `signal` (or `startup`), `spacing` apart, and
/// `undelivered_retry` after an undelivered hint.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LookupPacing {
    pub(crate) signal: (Duration, Duration),
    pub(crate) startup: (Duration, Duration),
    pub(crate) spacing: Duration,
    pub(crate) undelivered_retry: Duration,
}

pub(crate) const LOOKUP_PACING: LookupPacing = LookupPacing {
    signal: PROBE_DELAY,
    startup: STARTUP_PROBE_DELAY,
    spacing: LOOKUP_SPACING,
    undelivered_retry: UNDELIVERED_RETRY_DELAY,
};

/// A wait drawn uniformly from `range` (see [`PROBE_DELAY`]); its upper end without entropy.
pub(crate) fn lookup_delay(
    range: (Duration, Duration),
    entropy: &mut impl hub_crypto::EntropySource,
) -> Duration {
    let (min, max) = range;
    let span = u64::try_from(max.saturating_sub(min).as_millis()).unwrap_or(u64::MAX);
    if span == 0 {
        return min;
    }
    let mut bytes = [0_u8; 8];
    if entropy.fill(&mut bytes).is_err() {
        return max;
    }
    min + Duration::from_millis(u64::from_le_bytes(bytes) % (span.saturating_add(1)))
}

/// The friends whose backup copy this device holds, at most [`MAX_STARTUP_PROBES`].
fn held_backup_owners(app: &crate::HubApp, local: AccountId) -> Vec<AccountId> {
    app.store()
        .backup_buddies()
        .held_copies()
        .unwrap_or_default()
        .into_iter()
        .map(|held| held.owner)
        .filter(|owner| *owner != local)
        .take(MAX_STARTUP_PROBES)
        .collect()
}

/// What one lookup of a friend's restore locator came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    /// No live locator: the friend does not restore.
    NoRestore,
    /// The restoring device took this holder's hint.
    Offered,
    /// A live locator, but its restoring device did not take the hint, twice: it restarts or its
    /// network is not up yet (real network, rank 35). The restore runs, so it is looked at again
    /// soon ([`UNDELIVERED_RETRY_DELAY`]) rather than after a whole wait.
    Undelivered,
}

/// What the last lookup of each friend's locator came to.
type LastOutcomes = BTreeMap<AccountId, Result<ProbeOutcome, ShortCodeRegistryError>>;

/// Records `outcome` as `peer`'s last one; whether the log should have it. A watch lookup comes
/// back every few minutes for as long as this device holds the friend's backup, so it is said
/// only when it differs from the last one.
fn worth_saying(
    last: &mut LastOutcomes,
    peer: AccountId,
    cause: ProbeCause,
    outcome: Result<ProbeOutcome, ShortCodeRegistryError>,
) -> bool {
    last.insert(peer, outcome) != Some(outcome) || cause != ProbeCause::Watch
}

/// [`probe_within`] bounded by [`PROBE_TIMEOUT`].
#[cfg(test)]
pub(crate) async fn probe(
    registry: Arc<dyn ShortCodeRegistry>,
    endpoint: IrohEndpoint,
    grant: RestoreRendezvousGrant,
) -> Result<ProbeOutcome, ShortCodeRegistryError> {
    probe_within(PROBE_TIMEOUT, registry, endpoint, grant).await
}

/// Looks up the restore locator `grant` lets this device find, given up on after `timeout` as
/// unreachable, and, when one is live, tells the restoring device where this holder answers.
/// The hint's own connect, write and read deadlines bound the rest.
pub(crate) async fn probe_within(
    timeout: Duration,
    registry: Arc<dyn ShortCodeRegistry>,
    endpoint: IrohEndpoint,
    grant: RestoreRendezvousGrant,
) -> Result<ProbeOutcome, ShortCodeRegistryError> {
    let Some(locator) = tokio::time::timeout(timeout, live_locator(registry, &grant))
        .await
        .unwrap_or(Err(ShortCodeRegistryError::Unreachable))?
    else {
        return Ok(ProbeOutcome::NoRestore);
    };
    let destination = hub_net::endpoint_addr_from_hints(
        locator.claimant_endpoint_id,
        &locator.direct_addresses,
        &locator.relay_urls,
    )
    .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    let destination = dialable_remote(
        destination,
        endpoint.id(),
        hub_net::runs_in_privacy_mode(endpoint.id()),
    )
    .ok_or(ShortCodeRegistryError::Unreachable)?;
    let hint = holder_hint(
        &grant,
        &locator,
        IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        route_hints(&endpoint),
    );
    if send_hint(&endpoint, destination.clone(), &hint)
        .await
        .is_ok()
    {
        return Ok(ProbeOutcome::Offered);
    }
    tokio::time::sleep(HINT_RETRY_DELAY).await;
    Ok(match send_hint(&endpoint, destination, &hint).await {
        Ok(()) => ProbeOutcome::Offered,
        Err(_) => ProbeOutcome::Undelivered,
    })
}

/// The live restore locator `grant` opens, if one is published.
async fn live_locator(
    registry: Arc<dyn ShortCodeRegistry>,
    grant: &RestoreRendezvousGrant,
) -> Result<Option<RestoreLocatorBody>, ShortCodeRegistryError> {
    if grant.expires_at_ms <= hub_core::time::unix_now_ms_saturating() {
        return Ok(None);
    }
    let Some(packet) = registry.resolve_packet(&grant.locator_key).await? else {
        return Ok(None);
    };
    let record = restore_locator_record(&packet, &grant.locator_key)?;
    if let Some(hub_crypto::RestoreRecordKind::Parked(_)) =
        hub_crypto::restore_record_kind(&record.sealed)
    {
        // No restore runs. The owner signed this record; a friend keeps it on the relays, so
        // a restore after the owner's last device went silent still reads its generation.
        let _ = registry.publish_packet(&packet).await;
        return Ok(None);
    }
    // The last locator of a restore that ended stays until the owner parks again. It may be
    // sealed above this grant or in another epoch, so its age decides before it is opened.
    if restore_locator_is_over(record.issued_at_ms, unix_now_ms_saturating()) {
        return Ok(None);
    }
    let locator = hub_crypto::open_restore_locator(grant, &record.sealed)
        .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    if locator.issued_at_ms != record.issued_at_ms {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    Ok(locator
        .validate_at(unix_now_ms_saturating())
        .is_ok()
        .then_some(locator))
}

/// Sends `hint` to the restoring device at `destination` and waits for its acceptance.
async fn send_hint(
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    hint: &RecoveryHolderHint,
) -> Result<(), ShortCodeRegistryError> {
    let connection = HubDialer::new(HubProtocol::RestoreRendezvous)
        .connect(endpoint, destination)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    let mut stream = connection
        .open_bi()
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
    write_wire_body(stream.send_mut(), hint, limits.frame_write_timeout)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    stream
        .finish_request()
        .map_err(|_| ShortCodeRegistryError::Unreachable)?;
    stream
        .require_response_end(limits.frame_read_timeout)
        .await
        .map_err(|_| ShortCodeRegistryError::Unreachable)
}

/// The grants this device hands out this session, signed while the account root was open at
/// the network's start (`crate::AccountProtocolServer`), the only time the root opens for them:
/// no background root opening, so no keystore prompt. A device without the root has none and
/// does no work for grants; a contact accepted later in the session gets its grant at the next
/// network start.
pub(crate) struct GrantIssuer {
    pending: Vec<SignedRestoreRendezvousGrant>,
}

impl std::fmt::Debug for GrantIssuer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GrantIssuer")
            .field("pending", &self.pending.len())
            .finish_non_exhaustive()
    }
}

// Test hook: grant issuance runs on this test thread since its last reset,
// so tests running side by side never count each other's unlocks.
#[cfg(test)]
thread_local! {
    static GRANT_ISSUES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test hook: how many times this test thread ran grant issuance since its
/// last reset.
#[cfg(test)]
pub(crate) fn grant_issue_count_for_test() -> usize {
    GRANT_ISSUES.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn reset_grant_issue_count_for_test() {
    GRANT_ISSUES.with(|issues| issues.set(0));
}

impl crate::HubApp {
    /// Signs and queues the restore rendezvous grants due under the open root
    /// (SEC-2: grant signing is a root operation, never a start-time read).
    pub(crate) async fn issue_restore_rendezvous_grants(
        &self,
        root: &hub_crypto::RootVaultSession,
        now_ms: u64,
    ) {
        let account = root.root().account_id();
        #[cfg(test)]
        {
            GRANT_ISSUES.with(|issues| issues.set(issues.get() + 1));
        }
        let Ok(device) = self.unlock_local_device_platform_user().await else {
            return;
        };
        let Some(mut issuer) = GrantIssuer::prepare(self, account, root) else {
            return;
        };
        let queued = issuer.hand_out(self, device.signing_device(), account, now_ms);
        if !queued.is_empty() {
            tracing::debug!(count = queued.len(), "restore rendezvous grants queued");
        }
    }
}

impl GrantIssuer {
    /// Signs with the open `root` the grant of every accepted, unblocked contact of `local` not
    /// yet sent one under the current locator key, and forgets the sent rows of contacts no
    /// longer accepted. `None` when nothing is due.
    pub(crate) fn prepare(
        app: &crate::HubApp,
        local: AccountId,
        root: &hub_crypto::RootVaultSession,
    ) -> Option<Self> {
        if root.root().account_id() != local {
            return None;
        }
        let secrets = root.restore_rendezvous().ok()?;
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let (generation, expires_at_ms, holders) = due_holders(app, local, now_ms)?;
        // The parked record names the generation the friends are moving to, so a restore seals
        // its locator for them alone; every start republishes it.
        if app.store().restore_parked_packet().ok().flatten().is_none()
            && let Ok(packet) = secrets.sign_generation_packet(generation, now_ms)
        {
            let _ = app.store().keep_restore_parked_packet(generation, &packet);
        }
        // RT-12: every grant names the newest backup this device knows of.
        let newest_backup = app
            .store()
            .own_account_backup_versions()
            .state(local)
            .ok()
            .and_then(|state| state.newest_known());
        let pending = secrets
            .grants_until(holders, expires_at_ms, generation, newest_backup)
            .into_iter()
            .filter_map(|grant| root.root().sign_restore_rendezvous_grant(grant).ok())
            .collect::<Vec<_>>();
        (!pending.is_empty()).then_some(Self { pending })
    }

    /// Whether an accepted, unblocked contact of `local` is still owed its grant under
    /// `locator_key`, read without the root, so a start opens the root only when one is.
    pub(crate) fn due(app: &crate::HubApp, local: AccountId, _locator_key: [u8; 32]) -> bool {
        due_holders(app, local, hub_core::time::unix_now_ms_saturating()).is_some_and(
            |(_, _, holders)| {
                !holders.is_empty() || app.store().restore_parked_packet().ok().flatten().is_none()
            },
        )
    }

    /// Whether every grant went.
    pub(crate) fn is_done(&self) -> bool {
        self.pending.is_empty()
    }

    /// Queues each pending grant whose holder is still an accepted, unblocked contact, through
    /// `device`'s friend packet lane, and records it sent; one that does not queue waits for the
    /// next pass. Nothing is read when no grant is pending.
    pub(crate) fn hand_out(
        &mut self,
        app: &crate::HubApp,
        device: &DeviceKeyBundle,
        local: AccountId,
        now_ms: u64,
    ) -> Vec<hub_store::OutboxDelivery> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let (Ok(authority), Ok(content_type)) = (
            app.current_manifest_authority(local),
            ContentType::new(RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE.to_owned()),
        ) else {
            return Vec::new();
        };
        let mut queued = Vec::new();
        self.pending.retain(|signed| {
            let peer = signed.grant.holder;
            if !is_accepted_friend(app, local, peer) {
                return false;
            }
            let Ok(payload) = encode_canonical_body(signed).map(zeroize::Zeroizing::new) else {
                return false;
            };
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
                    let _ = app
                        .store()
                        .record_restore_rendezvous_grant_sent(peer, signed.grant.expires_at_ms);
                    app.signal_delivery_retry_for_new_work(local, peer);
                    queued.push(delivery);
                    false
                }
                Err(error) => {
                    tracing::debug!(?error, "restore rendezvous grant did not queue");
                    true
                }
            }
        });
        queued
    }
}

pub(crate) struct FriendRecoveryDiscovery {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}
impl FriendRecoveryDiscovery {
    /// Starts the grants and lookups of `local` (see the module doc), handing out `grants` --
    /// none on a device without the root.
    pub(crate) fn spawn(
        app: &Arc<crate::HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        local: AccountId,
        device: Arc<DeviceKeyBundle>,
        (grants, parking): (
            Option<GrantIssuer>,
            Option<Arc<hub_crypto::RestoreRendezvousSecrets>>,
        ),
    ) -> Self {
        Self::spawn_with_lookup_delay(
            app,
            endpoint,
            mode,
            local,
            device,
            (grants, parking),
            LOOKUP_PACING,
        )
    }

    /// [`Self::spawn`] with lookups waiting a random time in `lookup_delay` first.
    pub(crate) fn spawn_with_lookup_delay(
        app: &Arc<crate::HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        local: AccountId,
        device: Arc<DeviceKeyBundle>,
        (mut grants, parking): (
            Option<GrantIssuer>,
            Option<Arc<hub_crypto::RestoreRendezvousSecrets>>,
        ),
        pacing: LookupPacing,
    ) -> Self {
        let cancel = CancellationToken::new();
        let mut receiver = app.friend_recovery_hints.sender.subscribe();
        let mut invalidations = app.subscribe_state_invalidations();
        let weak = Arc::downgrade(app);
        let data_dir = app.store().data_dir().to_path_buf();
        let registry = locator_registry(app, &endpoint, mode);
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let pass = |app: &crate::HubApp, grants: &mut Option<GrantIssuer>| {
                prune_held_grants(app, local);
                revoke_departed_holders(app, local);
                if let Some(issuer) = grants.as_mut() {
                    let queued = issuer.hand_out(app, &device, local, unix_now_ms_saturating());
                    if !queued.is_empty() {
                        tracing::debug!(count = queued.len(), "restore rendezvous grants queued");
                    }
                    if issuer.is_done() {
                        *grants = None;
                    }
                }
            };
            if let Some(app) = weak.upgrade() {
                pass(&app, &mut grants);
            }
            // The owner keeps its parked record on the relays while a device of it runs. RT-2
            // (way D): a device holding the locator key parks a generation a revocation moved
            // to at once, without the root, and publishes it then.
            let mut parked_at: Option<tokio::time::Instant> = None;
            let mut republish_parked = |app: &crate::HubApp| {
                // Cross-machine rank 20/38: while this device's restore backup search is
                // open, its locator is the record under the key; a parked record would end it
                // for every friend ("no restore running") and raise its seal past the grants
                // they hold.
                if app
                    .store()
                    .local_identity()
                    .ok()
                    .flatten()
                    .is_some_and(|identity| {
                        identity.account_id() == local && app.restore_backup_search_open(identity)
                    })
                {
                    return;
                }
                if let Some(secrets) = parking.as_ref()
                    && matches!(app.store().restore_parked_packet(), Ok(None))
                    && let Ok(generation) = app.store().restore_seal_generation()
                    && generation > 0
                    && let Ok(packet) =
                        secrets.sign_generation_packet(generation, unix_now_ms_saturating())
                    && app
                        .store()
                        .keep_restore_parked_packet(generation, &packet)
                        .unwrap_or(false)
                {
                    parked_at = None;
                }
                let (Some(registry), Ok(Some(packet))) =
                    (registry.clone(), app.store().restore_parked_packet())
                else {
                    return;
                };
                if parked_at.is_some_and(|at| at.elapsed() < PARKED_REPUBLISH_EVERY) {
                    return;
                }
                parked_at = Some(tokio::time::Instant::now());
                tokio::spawn(async move {
                    if let Err(error) = registry.publish_packet(&packet).await {
                        tracing::debug!(
                            ?error,
                            "restore: the parked locator record did not go out"
                        );
                    }
                });
            };
            if let Some(app) = weak.upgrade() {
                republish_parked(&app);
            }
            let mut schedule = ProbeSchedule::load(&data_dir, unix_now_ms_saturating());
            let mut queued = BTreeMap::<AccountId, (RestoreRendezvousGrant, ProbeCause)>::new();
            // Friends whose live locator's device did not take the hint: when each is looked up
            // again, and the undelivered lookups in a row so far.
            let mut retries = BTreeMap::<AccountId, tokio::time::Instant>::new();
            let mut undelivered = BTreeMap::<AccountId, u8>::new();
            // What the last lookup of each friend came to.
            let mut watched = LastOutcomes::new();
            // #32: once per start, the held grants' owners, paced like every lookup.
            if registry.is_some()
                && let Some(app) = weak.upgrade()
            {
                for peer in app
                    .store()
                    .restore_rendezvous_grant_owners(local, MAX_STARTUP_PROBES)
                    .unwrap_or_default()
                {
                    if let Some(grant) = probe_grant(&app, &device, local, peer) {
                        queued.insert(peer, (grant, ProbeCause::Startup));
                    }
                }
            }
            let mut next_slot = tokio::time::Instant::now();
            let mut active = JoinSet::new();
            let mut watch =
                tokio::time::interval_at(tokio::time::Instant::now() + WATCH_EVERY, WATCH_EVERY);
            watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                while active.len() < MAX_ACTIVE_PROBES {
                    let Some((peer, (grant, cause))) = queued.pop_first() else {
                        break;
                    };
                    let Some(registry) = registry.as_ref() else {
                        continue;
                    };
                    let budget = weak
                        .upgrade()
                        .and_then(|app| app.current_view(local).ok())
                        .map_or(MIN_PROBES_PER_WINDOW, |view| {
                            probes_per_window(view.state().live_friend_slots as usize)
                        });
                    if !schedule.admit(peer, unix_now_ms_saturating(), cause, budget) {
                        tracing::debug!(
                            ?peer,
                            ?cause,
                            "restore: a friend's restore locator lookup waits"
                        );
                        continue;
                    }
                    if !cause.keeps_wait()
                        && let Err(error) = schedule.store(&data_dir)
                    {
                        tracing::debug!(?error, "friend restore lookup waits were not saved");
                    }
                    // #59: a friend that just asked to be friends again (a live link) is looked
                    // up at once; a watch lookup is tied to no event.
                    let range = match cause {
                        ProbeCause::Startup => pacing.startup,
                        ProbeCause::Restoring => (Duration::ZERO, Duration::ZERO),
                        ProbeCause::Watch => WATCH_PROBE_DELAY,
                        ProbeCause::FailedDelivery => pacing.signal,
                    };
                    if cause != ProbeCause::Watch {
                        tracing::info!(
                            ?peer,
                            ?cause,
                            "restore: looking up a friend's restore locator"
                        );
                    }
                    let at = (tokio::time::Instant::now() + lookup_delay(range, &mut OsEntropy))
                        .max(next_slot);
                    next_slot = at + pacing.spacing;
                    let lookup =
                        probe_within(PROBE_TIMEOUT, Arc::clone(registry), endpoint.clone(), grant);
                    active.spawn(async move {
                        tokio::time::sleep_until(at).await;
                        (peer, cause, lookup.await)
                    });
                }
                let next_retry = retries.values().min().copied();
                tokio::select! {
                    _ = token.cancelled() => break,
                    () = tokio::time::sleep_until(next_retry.unwrap_or_else(tokio::time::Instant::now)), if next_retry.is_some() => {
                        let Some(app) = weak.upgrade() else { break };
                        let now = tokio::time::Instant::now();
                        let due = retries
                            .iter()
                            .filter(|(_, at)| **at <= now)
                            .map(|(peer, _)| *peer)
                            .collect::<Vec<_>>();
                        for peer in due {
                            retries.remove(&peer);
                            // The restore runs: the friend's wait is skipped, as for a friend
                            // that asks to be friends again.
                            if let Some(grant) = probe_grant(&app, &device, local, peer) {
                                queued.insert(peer, (grant, ProbeCause::Restoring));
                            }
                        }
                    }
                    _ = watch.tick(), if registry.is_some() => {
                        let Some(app) = weak.upgrade() else { break };
                        republish_parked(&app);
                        for peer in held_backup_owners(&app, local) {
                            if queued.len() < MAX_QUEUED_PROBES
                                && !queued.contains_key(&peer)
                                && let Some(grant) = probe_grant(&app, &device, local, peer)
                            {
                                queued.insert(peer, (grant, ProbeCause::Watch));
                            }
                        }
                    }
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
                            pass(&app, &mut grants);
                            republish_parked(&app);
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    event = receiver.recv() => match event {
                        Ok((account, peer, cause)) if account == local => {
                            let Some(app) = weak.upgrade() else {
                                break;
                            };
                            if queued.len() < MAX_QUEUED_PROBES
                                && let Some(grant) = probe_grant(&app, &device, local, peer)
                            {
                                queued.insert(peer, (grant, cause));
                            }
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    Some(result) = active.join_next(), if !active.is_empty() => {
                        if let Ok((peer, cause, outcome)) = result {
                            // The watch comes back every few minutes: it says what it found when
                            // that changed.
                            let repeated = !worth_saying(&mut watched, peer, cause, outcome);
                            match &outcome {
                                _ if repeated => {}
                                Ok(ProbeOutcome::Offered) => tracing::info!(?peer, ?cause, "restore: offered the held backup to a friend's restoring device"),
                                Ok(ProbeOutcome::NoRestore) => tracing::info!(?peer, ?cause, "restore: a friend's restore locator shows no restore running"),
                                Ok(ProbeOutcome::Undelivered) => tracing::info!(?peer, ?cause, "restore: a friend's restoring device did not take the hint"),
                                Err(error) => tracing::info!(?peer, ?cause, ?error, "restore: looking up a friend's restore locator failed"),
                            }
                            if outcome == Ok(ProbeOutcome::Undelivered) {
                                let streak = undelivered.entry(peer).or_default();
                                *streak = streak.saturating_add(1);
                                if *streak <= MAX_UNDELIVERED_RETRIES {
                                    tracing::info!(?peer, attempt = *streak, "restore: looking a friend's restore locator up again soon");
                                    retries.insert(peer, tokio::time::Instant::now() + pacing.undelivered_retry);
                                    continue;
                                }
                            }
                            undelivered.remove(&peer);
                            let found = outcome == Ok(ProbeOutcome::Offered);
                            if cause.keeps_wait() && !found {
                                continue;
                            }
                            schedule.record(peer, found);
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
