//! Where short codes live (plan slice FF1): pkarr records, one per chunk of
//! a sealed ticket (`hub_crypto::short_code`), each signed by an Ed25519 key
//! derived from the code. The record key only places the record: whoever
//! holds a code can write there, so the ticket inside carries its own
//! publisher signature, which the code binds (R-FRIEND-1).
//!
//! [`PkarrShortCodeRegistry`] publishes and resolves them through pkarr
//! relays with iroh's own `PkarrRelayClient`, over the running endpoint's
//! TLS configuration and DNS resolver: the operator's own
//! ([`crate::relays::BUNDLED_PKARR_RELAY_URLS`]), which iroh's address
//! lookup uses too, and no others.
//!
//! A publish goes to every relay at once and succeeds while any takes it;
//! the [`ShortCodePublishReport`] names the relays that did not. A lookup
//! asks every relay at once too and takes the newest signed packet by its
//! timestamp, so a relay that missed a republish never serves a stale record
//! over a fresh one: once one relay returned a record, the others get
//! [`RESOLVE_GRACE`] more to answer, so a silent relay costs a found code
//! about that long. A lookup finds no record only when every relay answered
//! that it holds none. Each relay's request is bounded by
//! [`SHORT_CODE_REGISTRY_TIMEOUT`] and the relays run side by side, so a slow
//! or silent relay delays a call by that long at most and never stalls the
//! other.
//!
//! A relay may limit how fast one address writes: ours (nginx in front of
//! iroh-dns-server, `deploy/selfhost/relay-node.sh`) take
//! [`RELAY_IP_WRITE_BURST`] writes from one IP address at once and then one
//! every [`RELAY_IP_WRITE_REFILL`], for every device behind that address
//! together, while a short code is several records published back to back.
//! Each relay's writes from this process are paced to a share of that limit
//! (`WritePacer`): [`RELAY_WRITE_BURST`] at once and then one per
//! [`RELAY_WRITE_REFILL`], in the order they were asked for, rather than all
//! at once to collect "too many requests". A record whose code someone waits for on
//! screen ([`awaited`]) goes before the others and may use a small reserve on top
//! ([`RELAY_AWAITED_BURST`]). The endpoints' address records take their
//! turns in the same line (`endpoint::paced_pkarr`). Other writers behind the
//! same address -- the other devices of a household or an office -- spend the
//! same budget, so the relay can still answer "too many requests". Such a relay is not counted as failed: the record waits in
//! that relay's line and is tried again at its next turn, in the
//! background, until it is taken or [`RATE_LIMIT_PATIENCE`] has passed
//! since the publish asked. The publish returns as soon as every relay gave
//! its first answer, at its turn, and one of them took the record; when none
//! took it, as with the one bundled relay, it waits for the line, so a
//! publish that succeeded always means a relay holds the record.
//!
//! With the process's DHT node installed (`crate::dht`, Wave R1), the DHT is
//! one more store, last in preference: a record goes there too, in the
//! background, so a publish never waits for it while one of our relays took
//! the record, and a lookup asks it beside the relays, so a code still
//! resolves while they are gone. Whoever redeems a code from another build
//! asks the same DHT.
//!
//! A record is one pkarr signed packet: TXT strings under
//! [`SHORT_CODE_RECORD_NAME`] that together carry the chunk in base64url,
//! at most 255 characters each. A chunk of
//! [`hub_crypto::SHORT_CODE_CHUNK_BYTES`] comes to 975 DNS bytes, within
//! pkarr's 1,000.
//!
//! [`MemoryShortCodeRegistry`] keeps the same signed packets in memory, for
//! tests and for devices on a local-only network.
//!
//! Only a typed HTTP 404 means that a relay holds no record. Other HTTP
//! failures, including rate limits and server errors, keep the lookup
//! retryable; an error's display text never establishes absence.

use std::{
    collections::HashMap,
    fmt,
    future::Future,
    pin::Pin,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use data_encoding::BASE64URL_NOPAD;
use hub_crypto::SHORT_CODE_CHUNK_BYTES;
use iroh::{
    SecretKey,
    address_lookup::{PkarrError, PkarrRelayClient},
};
use iroh_dns::pkarr::SignedPacket;
use n0_future::{FuturesUnordered, StreamExt};
use tokio::time::Instant;
use url::Url;

#[cfg(any(test, feature = "swarm-hooks"))]
pub mod file;
mod lookup;
pub use lookup::{ShortCodeLookup, ShortCodeLookupError};

use crate::{IrohEndpoint, relays::bundled_pkarr_relays};

/// How far past the resolver's clock a packet may be dated and still be used:
/// the same allowance signed message times take ([`hub_core::limits::ALLOWED_CLOCK_SKEW_MS`]).
pub const PACKET_FUTURE_SKEW_MS: u64 = hub_crypto::LOOKUP_TICKET_CLOCK_TOLERANCE_MS;

/// Whether `packet`'s timestamp is not further past `now_ms` than the allowed
/// clock skew. A future-dated packet must never pin a record: any holder can
/// write one under a code's record keys.
fn packet_timestamp_acceptable(packet: &SignedPacket, now_ms: u64) -> bool {
    packet.timestamp().as_micros() / 1_000 <= now_ms.saturating_add(PACKET_FUTURE_SKEW_MS)
}

/// The DNS name, under the record's key, whose TXT strings carry a chunk.
pub const SHORT_CODE_RECORD_NAME: &str = "_hub";
/// The DNS TTL a record carries: how long a resolver may cache it.
pub const SHORT_CODE_RECORD_TTL_S: u32 = 300;
/// How long one publish or lookup may take at one relay; the relays run side
/// by side.
pub const SHORT_CODE_REGISTRY_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a lookup still waits for the other relays once one returned a
/// record, so the newest record wins when they all answer.
pub const RESOLVE_GRACE: Duration = Duration::from_secs(1);

/// How many writes our pkarr relays take from one IP address at once, for every
/// device behind it together: nginx's `limit_req ... burst=60` in
/// `deploy/selfhost/relay-node.sh`. Keep the two in step.
pub const RELAY_IP_WRITE_BURST: u32 = 60;
/// How often our pkarr relays give one IP address another write once its burst
/// is spent: nginx's `rate=1r/s` in `deploy/selfhost/relay-node.sh`.
pub const RELAY_IP_WRITE_REFILL: Duration = Duration::from_secs(1);
/// How many writes this process sends one relay at once: a thirtieth of what
/// one address may, so thirty devices starting together behind one address
/// (a household, an office, a carrier NAT, a bot swarm on one machine) still
/// fit the relay's burst.
pub const RELAY_WRITE_BURST: u32 = 2;
/// How many more writes go at once when someone waits for them ([`awaited`]): one short code's
/// records. A new account's code goes out a second time with the name just given, and must not
/// wait for the turns the first one took. They count like every other write, so the rate over
/// time stays the same, and fifteen devices starting together behind one address still fit the
/// relay's burst with all of theirs.
pub const RELAY_AWAITED_BURST: u32 = 2;
/// How often this process sends one relay another write once its burst is
/// spent: a quarter of what one address may, so other devices behind the same
/// address still get their turns.
pub const RELAY_WRITE_REFILL: Duration = Duration::from_secs(4);
const _: () = assert!(
    RELAY_WRITE_BURST * 30 <= RELAY_IP_WRITE_BURST
        && (RELAY_WRITE_BURST + RELAY_AWAITED_BURST) * 15 <= RELAY_IP_WRITE_BURST
        && RELAY_WRITE_REFILL.as_millis() >= 4 * RELAY_IP_WRITE_REFILL.as_millis(),
    "one process's pacing stays a share of what the relay allows one address"
);
/// What a write's turn adds to the refill, so the jitter on the way to the
/// relay never brings two writes closer together than the relay allows.
const RELAY_WRITE_MARGIN: Duration = Duration::from_millis(500);
/// How long a record may wait in a relay's line, from the publish that asked
/// for it, before that relay is given up on: about thirty writes at one per
/// turn, for a household or an office behind one address publishing at
/// once.
pub const RATE_LIMIT_PATIENCE: Duration = Duration::from_secs(2 * 60);

/// The longest TXT string DNS allows.
const TXT_STRING_CHARS: usize = 255;
/// The longest base64url text a record carries.
const MAX_RECORD_TEXT_CHARS: usize = (SHORT_CODE_CHUNK_BYTES * 4).div_ceil(3);

/// A registry call's future.
pub type ShortCodeRegistryFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Publishes and resolves short-code records (see the module doc).
pub trait ShortCodeRegistry: Send + Sync {
    /// Publishes `payload` as the record `seed`'s key signs, replacing any
    /// older one of that key. Fails only when no relay took it; the report
    /// names the relays that did not.
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>>;

    /// The payload of the record `seed`'s key signed; `None` when the
    /// registry holds none.
    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>>;

    /// Opens a complete publisher-bound ticket; replicas must not mix sealed publications.
    fn resolve_ticket<'a>(
        &'a self,
        code: ShortCodeLookup<'a>,
        now_ms: u64,
    ) -> ShortCodeRegistryFuture<'a, Result<hub_crypto::OpenedShortTicket, ShortCodeLookupError>>
    {
        Box::pin(lookup::single(self, code, now_ms))
    }

    /// Publishes `packet`, a complete signed pkarr packet in wire form (a
    /// restore locator, see [`restore_locator_record`]), replacing any older
    /// one of its key. Fails only when no relay took it. A registry that keeps
    /// only short codes refuses it as unreachable.
    fn publish_packet<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        let _ = packet;
        Box::pin(async { Err(ShortCodeRegistryError::Unreachable) })
    }

    /// The newest signed packet, in wire form, under the Ed25519 public key
    /// `key`; `None` when the registry holds none.
    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        let _ = key;
        Box::pin(async { Err(ShortCodeRegistryError::Unreachable) })
    }
}

/// What a publish that succeeded left undone: the relays that did not take
/// the record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortCodePublishReport {
    /// The URLs of the relays that refused the record or did not answer in
    /// time; empty while every relay took it.
    pub failed_relays: Vec<String>,
}

/// `payload` as the pkarr packet `seed`'s key signs.
pub fn short_code_packet(
    seed: &[u8; 32],
    payload: &[u8],
) -> Result<SignedPacket, ShortCodeRegistryError> {
    if payload.is_empty() || payload.len() > SHORT_CODE_CHUNK_BYTES {
        return Err(ShortCodeRegistryError::TooLarge);
    }
    let text = BASE64URL_NOPAD.encode(payload);
    let strings: Vec<&str> = text
        .as_bytes()
        .chunks(TXT_STRING_CHARS)
        .map(|chunk| std::str::from_utf8(chunk).expect("base64url is ASCII"))
        .collect();
    SignedPacket::from_txt_strings(
        &SecretKey::from_bytes(seed),
        SHORT_CODE_RECORD_NAME,
        strings,
        SHORT_CODE_RECORD_TTL_S,
    )
    .map_err(|_| ShortCodeRegistryError::TooLarge)
}

/// The payload `packet` carries, checked against its bounds.
pub fn short_code_payload(packet: &SignedPacket) -> Result<Vec<u8>, ShortCodeRegistryError> {
    let text: String = packet.txt_records(SHORT_CODE_RECORD_NAME).concat();
    if text.is_empty() || text.len() > MAX_RECORD_TEXT_CHARS {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    let payload = BASE64URL_NOPAD
        .decode(text.as_bytes())
        .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    if payload.len() > SHORT_CODE_CHUNK_BYTES {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    Ok(payload)
}

/// The public key a record of `seed` lives under.
fn record_key(seed: &[u8; 32]) -> iroh::PublicKey {
    SecretKey::from_bytes(seed).public()
}

/// How a relay refused a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RelayRefusal {
    /// "Too many requests": the relay limits how fast one address writes.
    RateLimited,
    /// Any other failure.
    Failed,
}

/// One pkarr relay's store of signed packets: all a [`PkarrShortCodeRegistry`]
/// asks of a relay. [`HttpPkarrRelay`] is the real one; the tests keep their
/// own.
trait PkarrRelay: fmt::Debug + Send + Sync {
    /// Sends `packet` to the relay.
    fn publish<'a>(
        &'a self,
        packet: &'a SignedPacket,
    ) -> ShortCodeRegistryFuture<'a, Result<(), RelayRefusal>>;

    /// The packet the relay holds under `key`; `None` when it holds none.
    fn resolve<'a>(
        &'a self,
        key: iroh::PublicKey,
    ) -> ShortCodeRegistryFuture<'a, Result<Option<SignedPacket>, ShortCodeRegistryError>>;
}

/// The Mainline DHT as a store of signed packets (see the module doc).
#[derive(Debug)]
struct DhtStore {
    node: Arc<crate::dht::DhtNode>,
}

impl PkarrRelay for DhtStore {
    fn publish<'a>(
        &'a self,
        packet: &'a SignedPacket,
    ) -> ShortCodeRegistryFuture<'a, Result<(), RelayRefusal>> {
        Box::pin(async move {
            self.node
                .put(packet)
                .await
                .map_err(|_| RelayRefusal::Failed)
        })
    }

    fn resolve<'a>(
        &'a self,
        key: iroh::PublicKey,
    ) -> ShortCodeRegistryFuture<'a, Result<Option<SignedPacket>, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.node
                .get(&key)
                .await
                .map_err(|_| ShortCodeRegistryError::Unreachable)
        })
    }
}

/// A pkarr relay reached over HTTP with iroh's client.
#[derive(Debug)]
struct HttpPkarrRelay {
    client: PkarrRelayClient,
}

impl PkarrRelay for HttpPkarrRelay {
    fn publish<'a>(
        &'a self,
        packet: &'a SignedPacket,
    ) -> ShortCodeRegistryFuture<'a, Result<(), RelayRefusal>> {
        Box::pin(async move {
            match self.client.publish(packet).await {
                Ok(()) => Ok(()),
                Err(error) if is_rate_limited(&error) => Err(RelayRefusal::RateLimited),
                Err(_) => Err(RelayRefusal::Failed),
            }
        })
    }

    fn resolve<'a>(
        &'a self,
        key: iroh::PublicKey,
    ) -> ShortCodeRegistryFuture<'a, Result<Option<SignedPacket>, ShortCodeRegistryError>> {
        Box::pin(async move {
            match self.client.resolve(key).await {
                Ok(packet) => Ok(Some(packet)),
                Err(error) if relay_answered_without_record(&error) => Ok(None),
                Err(_) => Err(ShortCodeRegistryError::Unreachable),
            }
        })
    }
}

/// One write's turn at a relay: the refill and the margin.
pub(crate) const WRITE_TURN: Duration = RELAY_WRITE_REFILL.saturating_add(RELAY_WRITE_MARGIN);
/// How far ahead of now the next turn may be for a write to go at once: the
/// rest of the burst.
const WRITE_BURST_AHEAD: Duration = WRITE_TURN.saturating_mul(RELAY_WRITE_BURST - 1);
/// The same for a write someone waits for, its reserve included.
const AWAITED_BURST_AHEAD: Duration =
    WRITE_TURN.saturating_mul(RELAY_WRITE_BURST + RELAY_AWAITED_BURST - 1);

tokio::task_local! {
    /// Set while the publishes a person waits for run (see [`awaited`]).
    static AWAITED: ();
}

/// Runs `publishing`, whose records a person waits for on screen: they go before the records
/// of this process nobody waits for, and may use [`RELAY_AWAITED_BURST`].
pub async fn awaited<F: Future>(publishing: F) -> F::Output {
    AWAITED.scope((), publishing).await
}

/// This process's writes to one relay, paced to the relay's limit on one
/// address the way the relay counts it, by the generic cell rate algorithm:
/// a write goes once the next turn is at most [`WRITE_BURST_AHEAD`] from
/// now, and moves it on by one [`WRITE_TURN`]. Turns are given in the order
/// they were asked for, so the pacer is also the relay's line, but for the
/// writes someone waits for: those have a line of their own, served first.
#[derive(Debug)]
pub(crate) struct WritePacer {
    /// The writes waiting for their turn, first come first served.
    line: tokio::sync::Mutex<()>,
    /// The ones someone waits for, and how many there are.
    awaited_line: tokio::sync::Mutex<()>,
    awaited: AtomicUsize,
    /// Told when one of those has had its turn.
    served: tokio::sync::Notify,
    /// When the next turn falls due, the burst aside.
    next: Mutex<Instant>,
}

impl WritePacer {
    fn new() -> Self {
        Self {
            line: tokio::sync::Mutex::new(()),
            awaited_line: tokio::sync::Mutex::new(()),
            awaited: AtomicUsize::new(0),
            served: tokio::sync::Notify::new(),
            next: Mutex::new(Instant::now()),
        }
    }

    /// Waits for the next turn to write and takes it; dropped while it
    /// waits, it takes none.
    pub(crate) async fn turn(&self) {
        let _first_in_line = self.line.lock().await;
        self.wait_for_turn(WRITE_BURST_AHEAD, true).await;
    }

    /// [`Self::turn`] of a write someone waits for: before the others, and up to
    /// [`RELAY_AWAITED_BURST`] writes sooner.
    async fn awaited_turn(&self) {
        struct Waiting<'a>(&'a WritePacer);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.awaited.fetch_sub(1, Ordering::AcqRel);
                self.0.served.notify_waiters();
            }
        }
        self.awaited.fetch_add(1, Ordering::AcqRel);
        let _waiting = Waiting(self);
        let _first_in_line = self.awaited_line.lock().await;
        self.wait_for_turn(AWAITED_BURST_AHEAD, false).await;
    }

    /// Takes the next turn once it is at most `ahead` from now; with `gives_way`, not while a
    /// write someone waits for has none yet.
    async fn wait_for_turn(&self, ahead: Duration, gives_way: bool) {
        loop {
            let served = self.served.notified();
            tokio::pin!(served);
            served.as_mut().enable();
            if gives_way && self.awaited.load(Ordering::Acquire) > 0 {
                served.await;
                continue;
            }
            let now = Instant::now();
            let at = {
                let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
                let due = (*next).max(now);
                match due.checked_sub(ahead) {
                    Some(at) if at > now => at,
                    _ => {
                        *next = due + WRITE_TURN;
                        return;
                    }
                }
            };
            // A refusal meanwhile can move the turn on: look again.
            tokio::time::sleep_until(at).await;
        }
    }

    /// The relay answered "too many requests": its budget for this address
    /// is spent, by this process or by another writer behind the address,
    /// so the next turn is one refill away whatever this process counted.
    pub(crate) fn spent(&self) {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        *next = (*next).max(Instant::now() + WRITE_TURN + WRITE_BURST_AHEAD);
    }
}

/// The pacer of the relay at `url`, one per relay in the process: every
/// registry on it writes from the same address, so they share its budget.
pub(crate) fn shared_pacer(url: &str) -> Arc<WritePacer> {
    static PACERS: LazyLock<Mutex<HashMap<String, Arc<WritePacer>>>> =
        LazyLock::new(Mutex::default);
    let mut pacers = PACERS.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(
        pacers
            .entry(url.to_owned())
            .or_insert_with(|| Arc::new(WritePacer::new())),
    )
}

/// One relay of a [`PkarrShortCodeRegistry`], with the URL that names it in a
/// [`ShortCodePublishReport`].
#[derive(Clone, Debug)]
struct RegistryRelay {
    url: String,
    relay: Arc<dyn PkarrRelay>,
    pacer: Arc<WritePacer>,
    /// How long one publish or lookup there may take.
    timeout: Duration,
    /// A slow store (the DHT): a publish goes there in the background, as a
    /// rate-limited record waits in a relay's line, so it delays no publish
    /// that a relay took.
    background: bool,
}

/// A relay's first answer to a publish.
#[derive(Debug)]
enum FirstAnswer {
    Taken,
    Refused,
    /// It was rate limited: the record waits in the relay's line, and the
    /// receiver tells whether the relay took it in the end.
    Retrying(tokio::sync::oneshot::Receiver<bool>),
}

impl RegistryRelay {
    fn new(url: String, relay: Arc<dyn PkarrRelay>, pacer: Arc<WritePacer>) -> Self {
        Self {
            url,
            relay,
            pacer,
            timeout: SHORT_CODE_REGISTRY_TIMEOUT,
            background: false,
        }
    }

    /// The process's DHT node as the registry's last store.
    fn dht(node: Arc<crate::dht::DhtNode>) -> Self {
        Self {
            url: "dht".to_owned(),
            relay: Arc::new(DhtStore { node }),
            pacer: shared_pacer("dht"),
            timeout: crate::dht::DHT_PUT_TIMEOUT,
            background: true,
        }
    }

    /// [`PkarrRelay::publish`] at this process's next turn to write there,
    /// given up on after [`SHORT_CODE_REGISTRY_TIMEOUT`]; a rate-limited
    /// record joins the line until [`RATE_LIMIT_PATIENCE`] from now, and a
    /// turn that does not come by then refuses it.
    async fn publish(&self, packet: &SignedPacket) -> FirstAnswer {
        if self.background {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let relay = self.clone();
            let packet = packet.clone();
            tokio::spawn(async move {
                let _ = sender.send(relay.try_publish(&packet).await.is_ok());
            });
            return FirstAnswer::Retrying(receiver);
        }
        let deadline = Instant::now() + RATE_LIMIT_PATIENCE;
        let turn = async {
            if AWAITED.try_with(|()| ()).is_ok() {
                self.pacer.awaited_turn().await;
            } else {
                self.pacer.turn().await;
            }
        };
        if tokio::time::timeout_at(deadline, turn).await.is_err() {
            return FirstAnswer::Refused;
        }
        match self.try_publish(packet).await {
            Ok(()) => FirstAnswer::Taken,
            Err(RelayRefusal::RateLimited) => {
                self.pacer.spent();
                FirstAnswer::Retrying(self.retry_later(packet.clone(), deadline))
            }
            Err(RelayRefusal::Failed) => FirstAnswer::Refused,
        }
    }

    async fn try_publish(&self, packet: &SignedPacket) -> Result<(), RelayRefusal> {
        tokio::time::timeout(self.timeout, self.relay.publish(packet))
            .await
            .unwrap_or(Err(RelayRefusal::Failed))
    }

    /// Tries `packet` again in the background, at the relay's next turns,
    /// until `deadline`.
    fn retry_later(
        &self,
        packet: SignedPacket,
        deadline: Instant,
    ) -> tokio::sync::oneshot::Receiver<bool> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let relay = self.clone();
        tokio::spawn(async move {
            let taken = relay.wait_in_line(&packet, deadline).await;
            if !taken {
                tracing::warn!(
                    relay = %relay.url,
                    "short codes: a relay did not take a record after waiting out its rate limit"
                );
            }
            let _ = sender.send(taken);
        });
        receiver
    }

    /// Whether the relay took `packet`, tried again at each of the relay's
    /// turns before `deadline` while it answers "too many requests".
    async fn wait_in_line(&self, packet: &SignedPacket, deadline: Instant) -> bool {
        loop {
            if tokio::time::timeout_at(deadline, self.pacer.turn())
                .await
                .is_err()
            {
                return false;
            }
            match self.try_publish(packet).await {
                Ok(()) => return true,
                Err(RelayRefusal::RateLimited) => self.pacer.spent(),
                Err(RelayRefusal::Failed) => return false,
            }
        }
    }

    /// [`PkarrRelay::resolve`], given up on after the store's timeout.
    async fn resolve(
        &self,
        key: iroh::PublicKey,
    ) -> Result<Option<SignedPacket>, ShortCodeRegistryError> {
        tokio::time::timeout(self.timeout, self.relay.resolve(key))
            .await
            .unwrap_or(Err(ShortCodeRegistryError::Unreachable))
    }
}

/// Publishes every record in `records`, each a seed and its payload, side by side;
/// the first failure ends the publish. A code's chunks go this way, so a silent
/// relay's timeout is paid once rather than once per chunk.
pub async fn publish_all(
    registry: &dyn ShortCodeRegistry,
    records: &[(&[u8; 32], &[u8])],
) -> Result<Vec<ShortCodePublishReport>, ShortCodeRegistryError> {
    let mut publishes: FuturesUnordered<_> = records
        .iter()
        .map(|(seed, payload)| registry.publish(seed, payload))
        .collect();
    let mut reports = Vec::with_capacity(records.len());
    while let Some(report) = publishes.next().await {
        reports.push(report?);
    }
    Ok(reports)
}

/// Short codes on pkarr relays, the operator's (see the module doc).
#[derive(Clone, Debug)]
pub struct PkarrShortCodeRegistry {
    /// The relays, the most preferred first.
    relays: Vec<RegistryRelay>,
}

impl PkarrShortCodeRegistry {
    /// Sends `packet` to every relay at once, as a short code's record goes,
    /// and returns once one took it: a slow relay's answer is not waited for
    /// (review R3-A-01). The relays still answering finish in the background,
    /// each bounded by its timeout and its line's patience; the report names
    /// the relays that failed by then.
    async fn publish_signed(
        &self,
        packet: &SignedPacket,
    ) -> Result<ShortCodePublishReport, ShortCodeRegistryError> {
        if !packet_timestamp_acceptable(packet, hub_core::time::unix_now_ms_saturating()) {
            return Err(ShortCodeRegistryError::Corrupt);
        }
        let mut answers: FuturesUnordered<_> = self
            .relays
            .iter()
            .cloned()
            .map(|relay| {
                let packet = packet.clone();
                async move {
                    let answer = relay.publish(&packet).await;
                    (relay.url, answer)
                }
            })
            .collect();
        let mut taken = false;
        let mut failed_relays = Vec::new();
        let mut lines = FuturesUnordered::new();
        let mut note = |(url, answer): (String, FirstAnswer), taken: &mut bool| match answer {
            FirstAnswer::Taken => *taken = true,
            FirstAnswer::Refused => failed_relays.push(url),
            FirstAnswer::Retrying(result) => {
                lines.push(async move { (url, result.await.unwrap_or(false)) });
            }
        };
        while !taken {
            match answers.next().await {
                Some(answer) => note(answer, &mut taken),
                None => break,
            }
        }
        // The answers already in count too; the rest go on in the background.
        while let Some(Some(answer)) = n0_future::future::poll_once(answers.next()).await {
            note(answer, &mut taken);
        }
        if !answers.is_empty() {
            tokio::spawn(async move {
                while let Some((url, answer)) = answers.next().await {
                    if matches!(answer, FirstAnswer::Refused) {
                        tracing::debug!(relay = %url, "short codes: a slow relay did not take a record");
                    }
                }
            });
        }
        // A relay that took the record makes the code usable; the
        // rate-limited ones finish in the background. Without one, the
        // publish waits for the first line to take it.
        while !taken {
            match lines.next().await {
                Some((_, true)) => taken = true,
                Some((url, false)) => failed_relays.push(url),
                None => return Err(ShortCodeRegistryError::Unreachable),
            }
        }
        Ok(ShortCodePublishReport { failed_relays })
    }

    /// The answers of every relay asked for `key` at once, in preference
    /// order: the packets they returned, and whether any did not answer. Once
    /// a packet came, the others get [`RESOLVE_GRACE`] more, and a relay still
    /// silent then counts as not having answered.
    async fn resolve_all(
        &self,
        key: iroh::PublicKey,
    ) -> Vec<Result<Option<SignedPacket>, ShortCodeRegistryError>> {
        let mut pending: FuturesUnordered<_> = self
            .relays
            .iter()
            .enumerate()
            .map(|(index, relay)| async move { (index, relay.resolve(key).await) })
            .collect();
        let mut answers: Vec<_> = self
            .relays
            .iter()
            .map(|_| Err(ShortCodeRegistryError::Unreachable))
            .collect();
        let mut grace_ends: Option<Instant> = None;
        loop {
            let next = match grace_ends {
                None => pending.next().await,
                Some(at) => match tokio::time::timeout_at(at, pending.next()).await {
                    Ok(next) => next,
                    Err(_) => break,
                },
            };
            let Some((index, answer)) = next else { break };
            if matches!(answer, Ok(Some(_))) {
                grace_ends.get_or_insert_with(|| Instant::now() + RESOLVE_GRACE);
            }
            answers[index] = answer;
        }
        answers
    }

    /// The newest packet any relay holds under `key`; `None` only when every
    /// relay answered that it holds none.
    async fn resolve_newest(
        &self,
        key: iroh::PublicKey,
    ) -> Result<Option<SignedPacket>, ShortCodeRegistryError> {
        let answers = self.resolve_all(key).await;
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let mut newest: Option<SignedPacket> = None;
        let mut unavailable = false;
        for answer in answers {
            match answer {
                Ok(Some(packet)) => {
                    if packet.public_key() != key {
                        return Err(ShortCodeRegistryError::Corrupt);
                    }
                    if !packet_timestamp_acceptable(&packet, now_ms) {
                        continue;
                    }
                    if newest
                        .as_ref()
                        .is_none_or(|old| packet.more_recent_than(old))
                    {
                        newest = Some(packet);
                    }
                }
                Ok(None) => {}
                Err(_) => unavailable = true,
            }
        }
        match newest {
            Some(packet) => Ok(Some(packet)),
            None if unavailable => Err(ShortCodeRegistryError::Unreachable),
            None => Ok(None),
        }
    }

    /// The registry on the build's pkarr relays, the bundled operator ones
    /// ([`crate::relays::BUNDLED_PKARR_RELAY_URLS`]), reached with
    /// `endpoint`'s TLS configuration and DNS resolver; refused
    /// [`ShortCodeRegistryError::Unreachable`] once the endpoint is closed.
    /// A server link's own pkarr relay is left out on purpose: whoever
    /// redeems a code knows only the bundled relays.
    pub fn new(endpoint: &IrohEndpoint) -> Result<Self, ShortCodeRegistryError> {
        let mut registry = Self::with_relays(endpoint, &bundled_pkarr_relays())?;
        if let Some(node) = crate::dht::installed() {
            registry.relays.push(RegistryRelay::dht(node));
        }
        Ok(registry)
    }

    /// The registry on the pkarr relays at `relays`, the most preferred
    /// first, paced together with every other registry of the process on
    /// the same relay; refused [`ShortCodeRegistryError::Unreachable`] when
    /// there are none or the endpoint is closed.
    pub fn with_relays(
        endpoint: &IrohEndpoint,
        relays: &[Url],
    ) -> Result<Self, ShortCodeRegistryError> {
        if relays.is_empty() {
            return Err(ShortCodeRegistryError::Unreachable);
        }
        let dns_resolver = endpoint
            .dns_resolver()
            .map_err(|_| ShortCodeRegistryError::Unreachable)?
            .clone();
        let relays = relays
            .iter()
            .map(|url| {
                RegistryRelay::new(
                    url.to_string(),
                    Arc::new(HttpPkarrRelay {
                        client: PkarrRelayClient::new(
                            url.clone(),
                            endpoint.tls_config().clone(),
                            dns_resolver.clone(),
                        ),
                    }),
                    shared_pacer(url.as_str()),
                )
            })
            .collect();
        Ok(Self { relays })
    }
}

/// A restore locator record (`hub_core::restore_locator`), read from a
/// signed packet: the sealed body its TXT strings carry, and the packet's
/// timestamp, the body's issue time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreLocatorRecord {
    pub sealed: Vec<u8>,
    pub issued_at_ms: u64,
}

/// The restore locator `packet` (a signed pkarr packet in wire form) carries
/// under the Ed25519 public key `key`. The signature is checked here; the
/// body is sealed, so only a holder of the account's grant opens it.
pub fn restore_locator_record(
    packet: &[u8],
    key: &[u8; 32],
) -> Result<RestoreLocatorRecord, ShortCodeRegistryError> {
    use hub_core::restore_locator::{RESTORE_LOCATOR_RECORD_NAME, RESTORE_LOCATOR_SEALED_BYTES};
    let packet = SignedPacket::from_bytes(packet).map_err(|_| ShortCodeRegistryError::Corrupt)?;
    if packet.public_key().as_bytes() != key {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    let text = packet.txt_records(RESTORE_LOCATOR_RECORD_NAME).concat();
    if text.is_empty() || text.len() > (RESTORE_LOCATOR_SEALED_BYTES * 4).div_ceil(3) {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    let sealed = BASE64URL_NOPAD
        .decode(text.as_bytes())
        .map_err(|_| ShortCodeRegistryError::Corrupt)?;
    let micros = packet.timestamp().as_micros();
    if micros % 1000 != 0 {
        return Err(ShortCodeRegistryError::Corrupt);
    }
    Ok(RestoreLocatorRecord {
        sealed,
        issued_at_ms: micros / 1000,
    })
}

impl ShortCodeRegistry for PkarrShortCodeRegistry {
    fn resolve_ticket<'a>(
        &'a self,
        code: ShortCodeLookup<'a>,
        now_ms: u64,
    ) -> ShortCodeRegistryFuture<'a, Result<hub_crypto::OpenedShortTicket, ShortCodeLookupError>>
    {
        Box::pin(lookup::replicas(self, code, now_ms))
    }

    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            let packet = short_code_packet(seed, payload)?;
            self.publish_signed(&packet).await
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let key = record_key(seed);
            let answers = self.resolve_all(key).await;
            let mut packets = Vec::new();
            let mut unreachable = false;
            for answer in answers {
                match answer {
                    Ok(Some(packet)) => packets.push(packet),
                    Ok(None) => {}
                    Err(_) => unreachable = true,
                }
            }
            // The packets come in preference order, and a tie keeps the
            // earlier one.
            let newest = packets.into_iter().reduce(|held, packet| {
                if packet.more_recent_than(&held) {
                    packet
                } else {
                    held
                }
            });
            match newest {
                Some(packet) => short_code_payload(&packet).map(Some),
                // A relay that did not answer may hold the record.
                None if unreachable => Err(ShortCodeRegistryError::Unreachable),
                None => Ok(None),
            }
        })
    }

    fn publish_packet<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            let packet =
                SignedPacket::from_bytes(packet).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            self.publish_signed(&packet).await
        })
    }

    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let key =
                iroh::PublicKey::from_bytes(key).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            Ok(self
                .resolve_newest(key)
                .await?
                .map(|packet| packet.as_bytes().to_vec()))
        })
    }
}

/// Whether `error`, from iroh's pkarr client, is the relay's "too many
/// requests" (HTTP 429).
pub(crate) fn is_rate_limited(error: &PkarrError) -> bool {
    matches!(error, PkarrError::HttpRequest { status, .. } if status.as_u16() == 429)
}

/// Whether `error`, from iroh's pkarr client, is the relay's answer that it
/// holds no record (see the module doc).
fn relay_answered_without_record(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(error) = current {
        if matches!(error.downcast_ref::<PkarrError>(),
            Some(PkarrError::HttpRequest { status, .. }) if status.as_u16() == 404)
        {
            return true;
        }
        current = error.source();
    }
    false
}

/// Short codes in memory, as signed packets (see the module doc).
#[derive(Debug, Default)]
pub struct MemoryShortCodeRegistry {
    /// Each key's newest packet, in its wire form.
    records: Mutex<HashMap<iroh::PublicKey, Vec<u8>>>,
    unreachable: AtomicBool,
}

impl MemoryShortCodeRegistry {
    /// Makes every call fail [`ShortCodeRegistryError::Unreachable`] while
    /// `unreachable`, as a relay that is down.
    pub fn set_unreachable(&self, unreachable: bool) {
        self.unreachable.store(unreachable, Ordering::Relaxed);
    }

    /// How many records it holds.
    pub fn record_count(&self) -> usize {
        self.records().len()
    }

    /// Forgets every record, as a relay that let them lapse.
    pub fn clear(&self) {
        self.records().clear();
    }

    fn records(&self) -> std::sync::MutexGuard<'_, HashMap<iroh::PublicKey, Vec<u8>>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn reachable(&self) -> Result<(), ShortCodeRegistryError> {
        if self.unreachable.load(Ordering::Relaxed) {
            Err(ShortCodeRegistryError::Unreachable)
        } else {
            Ok(())
        }
    }
}

impl ShortCodeRegistry for MemoryShortCodeRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let packet = short_code_packet(seed, payload)?;
            let mut records = self.records();
            let newer = records
                .get(&packet.public_key())
                .and_then(|bytes| SignedPacket::from_bytes(bytes).ok())
                .is_none_or(|held| !held.more_recent_than(&packet));
            if newer {
                records.insert(packet.public_key(), packet.as_bytes().to_vec());
            }
            Ok(ShortCodePublishReport::default())
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let Some(bytes) = self.records().get(&record_key(seed)).cloned() else {
                return Ok(None);
            };
            let packet =
                SignedPacket::from_bytes(&bytes).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            short_code_payload(&packet).map(Some)
        })
    }

    fn publish_packet<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let packet =
                SignedPacket::from_bytes(packet).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            let mut records = self.records();
            let newer = records
                .get(&packet.public_key())
                .and_then(|bytes| SignedPacket::from_bytes(bytes).ok())
                .is_none_or(|held| !held.more_recent_than(&packet));
            if newer {
                records.insert(packet.public_key(), packet.as_bytes().to_vec());
            }
            Ok(ShortCodePublishReport::default())
        })
    }

    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.reachable()?;
            let key =
                iroh::PublicKey::from_bytes(key).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            Ok(self.records().get(&key).cloned())
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ShortCodeRegistryError {
    #[error("the restore locator has expired or is not yet valid")]
    Expired,
    #[error("the record does not fit one pkarr packet")]
    TooLarge,
    #[error("the record found is malformed")]
    Corrupt,
    #[error("the short-code registry is unreachable")]
    Unreachable,
}

/// A simulated pkarr relay for this crate's tests and other crates' (the
/// `test-support` feature, which no shipped build enables): records in
/// memory, a chosen health, forced "too many requests" answers, and
/// iroh-dns-server's limit on writes from one address.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use iroh_dns::pkarr::SignedPacket;

    use super::{
        PkarrRelay, PkarrShortCodeRegistry, RELAY_WRITE_BURST, RELAY_WRITE_REFILL, RegistryRelay,
        RelayRefusal, ShortCodeRegistryError, ShortCodeRegistryFuture, WritePacer, record_key,
    };

    /// How a simulated relay answers.
    #[derive(Clone, Copy, Debug)]
    pub enum Health {
        /// Every call is answered at once.
        Up,
        /// Every call fails, as a relay that is down.
        Down,
        /// No call is ever answered, as a relay that hangs.
        Silent,
    }

    /// A pkarr relay in memory.
    #[derive(Debug)]
    pub struct SimulatedRelay {
        packets: Mutex<HashMap<iroh::PublicKey, SignedPacket>>,
        health: Mutex<Health>,
        read_delay: Mutex<Option<(iroh::PublicKey, Duration)>>,
        /// How many of the next publishes it answers "too many requests".
        rate_limited: Mutex<usize>,
        /// iroh-dns-server's limit on the one address every write here
        /// comes from, once set: when its next write falls due, the burst
        /// aside.
        limit: Mutex<Option<tokio::time::Instant>>,
        /// How many publishes it answered "too many requests".
        refusals: Mutex<usize>,
        /// Each record it took, with when.
        taken: Mutex<Vec<(iroh::PublicKey, tokio::time::Instant)>>,
    }

    impl SimulatedRelay {
        pub fn new(health: Health) -> Arc<Self> {
            Arc::new(Self {
                packets: Mutex::default(),
                health: Mutex::new(health),
                read_delay: Mutex::default(),
                rate_limited: Mutex::default(),
                limit: Mutex::default(),
                refusals: Mutex::default(),
                taken: Mutex::default(),
            })
        }

        /// Limits writes to this process's share of a relay's limit, every one
        /// from the same address: [`RELAY_WRITE_BURST`] at once, then one per
        /// [`RELAY_WRITE_REFILL`] exactly.
        pub fn limited() -> Arc<Self> {
            let relay = Self::new(Health::Up);
            *relay.limit.lock().unwrap() = Some(tokio::time::Instant::now());
            relay
        }

        /// Another writer behind the same address spends the whole burst.
        pub fn spend_budget(&self) {
            let mut limit = self.limit.lock().unwrap();
            let next = limit.expect("a limited relay");
            let now = tokio::time::Instant::now();
            *limit = Some(next.max(now) + RELAY_WRITE_REFILL * RELAY_WRITE_BURST);
        }

        /// Another writer behind the same address writes once, as iroh's
        /// address publisher does when the network comes up; whether the
        /// relay took it.
        pub fn other_write(&self) -> bool {
            self.admits()
        }

        /// Whether the limit lets a write in now, counting it if so.
        fn admits(&self) -> bool {
            let mut limit = self.limit.lock().unwrap();
            let Some(next) = *limit else {
                return true;
            };
            let now = tokio::time::Instant::now();
            let due = next.max(now);
            if due - now > RELAY_WRITE_REFILL * (RELAY_WRITE_BURST - 1) {
                return false;
            }
            *limit = Some(due + RELAY_WRITE_REFILL);
            true
        }

        pub fn refusals(&self) -> usize {
            *self.refusals.lock().unwrap()
        }

        pub fn set_health(&self, health: Health) {
            *self.health.lock().unwrap() = health;
        }

        /// Delays one record's read without slowing the relay's other records.
        pub fn delay_read(&self, seed: &[u8; 32], delay: Duration) {
            *self.read_delay.lock().unwrap() = Some((record_key(seed), delay));
        }

        /// Answers the next `publishes` publishes "too many requests".
        pub fn rate_limit(&self, publishes: usize) {
            *self.rate_limited.lock().unwrap() = publishes;
        }

        pub fn taken(&self) -> Vec<(iroh::PublicKey, tokio::time::Instant)> {
            self.taken.lock().unwrap().clone()
        }

        /// Keeps `packet` unless the relay holds a newer one, as a relay does.
        pub fn store(&self, packet: &SignedPacket) {
            let mut packets = self.packets.lock().unwrap();
            let newer = packets
                .get(&packet.public_key())
                .is_none_or(|held| packet.more_recent_than(held));
            if newer {
                packets.insert(packet.public_key(), packet.clone());
            }
        }

        /// The packet the relay holds for `seed`'s record, if any.
        pub fn holds(&self, seed: &[u8; 32]) -> Option<SignedPacket> {
            self.packets.lock().unwrap().get(&record_key(seed)).cloned()
        }

        /// Answers as its health allows: at once, with a failure, or never.
        async fn answer(&self) -> Result<(), ShortCodeRegistryError> {
            let health = *self.health.lock().unwrap();
            match health {
                Health::Up => Ok(()),
                Health::Down => Err(ShortCodeRegistryError::Unreachable),
                Health::Silent => std::future::pending().await,
            }
        }
    }

    impl PkarrRelay for SimulatedRelay {
        fn publish<'a>(
            &'a self,
            packet: &'a SignedPacket,
        ) -> ShortCodeRegistryFuture<'a, Result<(), RelayRefusal>> {
            Box::pin(async move {
                self.answer().await.map_err(|_| RelayRefusal::Failed)?;
                {
                    let mut rate_limited = self.rate_limited.lock().unwrap();
                    if *rate_limited > 0 || !self.admits() {
                        *rate_limited = rate_limited.saturating_sub(1);
                        *self.refusals.lock().unwrap() += 1;
                        return Err(RelayRefusal::RateLimited);
                    }
                }
                self.store(packet);
                self.taken
                    .lock()
                    .unwrap()
                    .push((packet.public_key(), tokio::time::Instant::now()));
                Ok(())
            })
        }

        fn resolve<'a>(
            &'a self,
            key: iroh::PublicKey,
        ) -> ShortCodeRegistryFuture<'a, Result<Option<SignedPacket>, ShortCodeRegistryError>>
        {
            Box::pin(async move {
                self.answer().await?;
                let delay = *self.read_delay.lock().unwrap();
                if let Some((delayed, delay)) = delay
                    && delayed == key
                {
                    tokio::time::sleep(delay).await;
                }
                Ok(self.packets.lock().unwrap().get(&key).cloned())
            })
        }
    }

    impl PkarrShortCodeRegistry {
        /// A registry over the simulated `relays`, the most preferred first,
        /// named `relay 0`, `relay 1` and so on, each with a pacer of its own.
        #[must_use]
        pub fn over_simulated(relays: &[&Arc<SimulatedRelay>]) -> Self {
            Self {
                relays: relays
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, relay)| {
                        RegistryRelay::new(
                            format!("relay {index}"),
                            Arc::clone(relay) as Arc<dyn PkarrRelay>,
                            Arc::new(WritePacer::new()),
                        )
                    })
                    .collect(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        test_support::{Health, SimulatedRelay as FakeRelay},
        *,
    };
    use hub_crypto::CodeSubject;
    use n0_future::join_all;

    /// A restore locator lives under the words-derived locator key, never the
    /// account id: looking the account id up finds nothing, and the record
    /// reads back sealed, opened only with a grant.
    #[tokio::test]
    async fn a_restore_locator_lives_under_its_locator_key_sealed() {
        use hub_core::{
            ids::{AccountId, IrohEndpointId},
            restore_locator::RestoreLocatorBody,
            wire::WireVersion,
        };
        let words = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon about";
        let mnemonic = hub_crypto::AccountMnemonic::import(words).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let body = RestoreLocatorBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            claimant_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            nonce: [5; 32],
            issued_at_ms: 1000,
            expires_at_ms: 301000,
            direct_addresses: hub_core::manifest::DirectAddresses::new(vec![]).unwrap(),
            relay_urls: hub_core::manifest::RelayUrls::new(vec![]).unwrap(),
        };
        let secrets = mnemonic.derive_restore_rendezvous().unwrap();
        let key = secrets.locator_key();
        let packet = secrets
            .sign_locator_packet(&body, 0, &mut hub_crypto::OsEntropy)
            .unwrap();
        let registry = MemoryShortCodeRegistry::default();
        registry.publish_packet(&packet).await.unwrap();
        assert_eq!(
            registry.resolve_packet(account.as_bytes()).await.unwrap(),
            None
        );
        let found = registry.resolve_packet(&key).await.unwrap().unwrap();
        let record = restore_locator_record(&found, &key).unwrap();
        assert_eq!(record.issued_at_ms, 1000);
        let grant = secrets.grant_for(AccountId::from_bytes([9; 32])).unwrap();
        assert_eq!(
            hub_crypto::open_restore_locator(&grant, &record.sealed).unwrap(),
            body
        );
        assert_eq!(
            restore_locator_record(&found, account.as_bytes()),
            Err(ShortCodeRegistryError::Corrupt)
        );
        let wire = SignedPacket::from_bytes(&found).unwrap();
        assert!(short_code_payload(&wire).is_err());
        let mut changed = found.clone();
        changed[104] ^= 1;
        assert!(SignedPacket::from_bytes(&changed).is_err());
        assert_eq!(
            registry.publish_packet(&changed).await.unwrap_err(),
            ShortCodeRegistryError::Corrupt
        );
    }

    fn seed(byte: u8) -> [u8; 32] {
        [byte; 32]
    }

    #[test]
    fn a_full_chunk_fits_one_packet_and_reads_back() {
        let payload: Vec<u8> = (0..SHORT_CODE_CHUNK_BYTES)
            .map(|index| index as u8)
            .collect();
        let packet = short_code_packet(&seed(1), &payload).unwrap();
        assert!(packet.encoded_packet().len() <= 1_000);
        assert_eq!(packet.public_key(), record_key(&seed(1)));
        assert_eq!(short_code_payload(&packet).unwrap(), payload);

        let wire = SignedPacket::from_bytes(packet.as_bytes()).unwrap();
        assert_eq!(short_code_payload(&wire).unwrap(), payload);
        assert_eq!(
            short_code_packet(&seed(1), &[0; SHORT_CODE_CHUNK_BYTES + 1]).unwrap_err(),
            ShortCodeRegistryError::TooLarge
        );
        assert_eq!(
            short_code_packet(&seed(1), &[]).unwrap_err(),
            ShortCodeRegistryError::TooLarge
        );
    }

    /// The record key of one fixed seed (the first record of the retired
    /// unbound code `7K2P-9QXM`): a record lives under its seed's Ed25519
    /// public key.
    #[test]
    fn the_record_key_matches_its_vector() {
        let seed: [u8; 32] = [
            0x20, 0x3d, 0x02, 0x36, 0x38, 0xec, 0x03, 0x2b, 0x5e, 0x79, 0x5b, 0x97, 0xe0, 0xac,
            0xfa, 0x3c, 0x2e, 0xd2, 0x8d, 0x09, 0x7d, 0x42, 0xc3, 0x4c, 0xd1, 0x56, 0x92, 0x10,
            0x7b, 0x49, 0xb6, 0x8c,
        ];
        let expected: [u8; 32] = [
            0xd2, 0xc9, 0xa0, 0x84, 0x78, 0x89, 0x57, 0x20, 0x3a, 0x2d, 0x2a, 0x61, 0x78, 0x86,
            0xf1, 0xf1, 0xac, 0x6a, 0x06, 0x09, 0x60, 0x7d, 0x95, 0x0e, 0xa8, 0x86, 0x33, 0x82,
            0xe9, 0x88, 0x49, 0x6c,
        ];
        assert_eq!(*record_key(&seed).as_bytes(), expected);
    }

    #[tokio::test]
    async fn the_memory_registry_keeps_the_newest_record_and_can_go_down() {
        let registry = MemoryShortCodeRegistry::default();
        assert_eq!(registry.resolve(&seed(2)).await.unwrap(), None);
        registry.publish(&seed(2), b"first").await.unwrap();
        registry.publish(&seed(2), b"second").await.unwrap();
        assert_eq!(
            registry.resolve(&seed(2)).await.unwrap(),
            Some(b"second".to_vec())
        );
        assert_eq!(registry.resolve(&seed(3)).await.unwrap(), None);
        assert_eq!(registry.record_count(), 1);

        registry.set_unreachable(true);
        assert_eq!(
            registry.resolve(&seed(2)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        assert_eq!(
            registry.publish(&seed(2), b"third").await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        registry.set_unreachable(false);
        registry.clear();
        assert_eq!(registry.resolve(&seed(2)).await.unwrap(), None);
    }

    #[test]
    fn a_relay_answer_without_a_record_is_told_from_a_failure() {
        let missing = std::io::Error::other("Error resolving http request");
        assert!(
            !relay_answered_without_record(&missing),
            "a display label shared by all HTTP errors is not proof of absence"
        );
        let down = std::io::Error::other("Error sending http request");
        assert!(!relay_answered_without_record(&down));
    }

    /// The registry the app builds is on the operator's pkarr relays and no
    /// other, and its relays share the process's pacers.
    #[tokio::test]
    async fn the_default_registry_is_on_our_pkarr_relays_alone() {
        let endpoint = crate::EndpointConfig::new(
            SecretKey::from_bytes(&[0xa8; 32]),
            crate::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let registry = PkarrShortCodeRegistry::new(&endpoint).unwrap();
        let urls: Vec<&str> = registry
            .relays
            .iter()
            .map(|relay| relay.url.as_str())
            .collect();
        assert_eq!(urls, crate::relays::BUNDLED_PKARR_RELAY_URLS);
        let again = PkarrShortCodeRegistry::new(&endpoint).unwrap();
        for (relay, same) in registry.relays.iter().zip(&again.relays) {
            assert!(Arc::ptr_eq(&relay.pacer, &same.pacer));
        }
        endpoint.close().await;
    }

    /// Publishes a record under each of `seeds` through `registry`, one
    /// after the other as a short code's records go; the time each publish
    /// returned.
    async fn publish_code(
        registry: &PkarrShortCodeRegistry,
        seeds: &[[u8; 32]],
    ) -> Vec<tokio::time::Instant> {
        let mut returned = Vec::new();
        for seed in seeds {
            let report = registry.publish(seed, b"chunk").await.unwrap();
            assert_eq!(report, ShortCodePublishReport::default());
            returned.push(tokio::time::Instant::now());
        }
        returned
    }

    /// Whether `elapsed` is one timeout: the relays ran side by side.
    fn is_one_timeout(elapsed: Duration) -> bool {
        elapsed >= SHORT_CODE_REGISTRY_TIMEOUT && elapsed < 2 * SHORT_CODE_REGISTRY_TIMEOUT
    }

    #[tokio::test]
    async fn a_publish_reaches_every_relay() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        let report = registry.publish(&seed(4), b"both").await.unwrap();
        assert_eq!(report, ShortCodePublishReport::default());
        let on_ours = ours.holds(&seed(4)).expect("our relay holds the record");
        let on_theirs = theirs
            .holds(&seed(4))
            .expect("the other relay holds the record");
        assert_eq!(on_ours, on_theirs);
        assert_eq!(short_code_payload(&on_ours).unwrap(), b"both");

        assert_eq!(
            registry.publish(&seed(4), &[]).await.unwrap_err(),
            ShortCodeRegistryError::TooLarge
        );
    }

    #[tokio::test]
    async fn a_publish_succeeds_while_one_relay_takes_it_and_names_the_others() {
        let ours = FakeRelay::new(Health::Down);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        let report = registry.publish(&seed(5), b"one").await.unwrap();
        assert_eq!(report.failed_relays, vec!["relay 0".to_owned()]);
        assert!(ours.holds(&seed(5)).is_none());
        assert!(theirs.holds(&seed(5)).is_some());

        ours.set_health(Health::Up);
        theirs.set_health(Health::Down);
        let report = registry.publish(&seed(5), b"other").await.unwrap();
        assert_eq!(report.failed_relays, vec!["relay 1".to_owned()]);

        ours.set_health(Health::Down);
        assert_eq!(
            registry.publish(&seed(5), b"none").await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
    }

    #[tokio::test]
    async fn a_lookup_falls_back_when_our_relay_has_nothing_or_is_down() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        theirs.store(&short_code_packet(&seed(6), b"fallback").unwrap());
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        assert_eq!(
            registry.resolve(&seed(6)).await.unwrap(),
            Some(b"fallback".to_vec())
        );
        ours.set_health(Health::Down);
        assert_eq!(
            registry.resolve(&seed(6)).await.unwrap(),
            Some(b"fallback".to_vec())
        );
    }

    #[tokio::test]
    async fn a_lookup_takes_the_newer_record_from_whichever_relay_holds_it() {
        let older = short_code_packet(&seed(7), b"older").unwrap();
        let newer = short_code_packet(&seed(7), b"newer").unwrap();
        assert!(newer.more_recent_than(&older));

        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        ours.store(&older);
        theirs.store(&newer);
        assert_eq!(
            registry.resolve(&seed(7)).await.unwrap(),
            Some(b"newer".to_vec())
        );

        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        ours.store(&newer);
        theirs.store(&older);
        assert_eq!(
            registry.resolve(&seed(7)).await.unwrap(),
            Some(b"newer".to_vec())
        );
    }

    /// A record of `seed`'s key carrying `payload`, signed as of `at`: what
    /// a code holder can make for any time it likes.
    fn forged_packet(
        seed: &[u8; 32],
        payload: &[u8],
        at: iroh_dns::pkarr::Timestamp,
    ) -> SignedPacket {
        let honest = short_code_packet(seed, payload).unwrap();
        let encoded = honest.encoded_packet();
        let mut message = format!("3:seqi{}e1:v{}:", at.as_micros(), encoded.len()).into_bytes();
        message.extend_from_slice(encoded);
        let key = iroh::SecretKey::from_bytes(seed);
        let signature = key.sign(&message);
        let packet = SignedPacket::from_parts_unchecked(
            key.public().as_bytes(),
            &signature.to_bytes(),
            at,
            encoded,
        )
        .unwrap();
        SignedPacket::from_bytes(packet.as_bytes()).expect("a validly signed forged packet")
    }

    /// M4: the records a code holder can write (garbage, a future-dated
    /// packet, a record that opens to nothing) never hide a valid ticket from
    /// another relay; a retirement only its publisher can sign wins over the
    /// older ticket and reads as no record.
    #[tokio::test]
    async fn only_a_signed_retirement_or_a_valid_ticket_wins_the_lookup() {
        use hub_crypto::{
            CodeSubject, LOOKUP_TICKET_LIFETIME_MS, OsEntropy, PermanentCode, ShortCodePublisher,
            ShortTicket, ShortTicketKind, seal_permanent_ticket, seal_retirement,
        };
        let now = hub_core::time::unix_now_ms_saturating();
        let publisher = ShortCodePublisher::generate(&mut OsEntropy).unwrap();
        let secret = [0x41; 16];
        let code = PermanentCode::bind(&publisher.public_key(), &secret, CodeSubject::None);
        let lookup = || ShortCodeLookup::Permanent(&code);
        let chunks = seal_permanent_ticket(
            &code,
            &secret,
            &publisher,
            CodeSubject::None,
            &ShortTicket {
                kind: ShortTicketKind::FriendInvite,
                ticket: b"invite",
                label: None,
                expires_at_ms: Some(now + LOOKUP_TICKET_LIFETIME_MS),
                friend_request_work_bits: 0,
            },
            now,
            &mut OsEntropy,
        )
        .unwrap();
        assert_eq!(chunks.len(), 1);
        let seed = code.record_seed(0);
        let ticket = short_code_packet(&seed, &chunks[0]).unwrap();

        // Newer garbage on one relay does not hide the ticket on the other.
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        let garbage = short_code_packet(&seed, &[1, 7, 7, 7]).unwrap();
        assert!(garbage.more_recent_than(&ticket));
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        ours.store(&ticket);
        theirs.store(&garbage);
        let opened = registry.resolve_ticket(lookup(), now).await.unwrap();
        assert_eq!(opened.kind, ShortTicketKind::FriendInvite);

        // A future-dated packet that does not open loses to the valid ticket.
        let far = iroh_dns::pkarr::Timestamp::from_micros((now + 365 * 86_400_000) * 1_000);
        let forged = forged_packet(&seed, &[1, 9, 9], far);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        theirs.store(&forged);
        assert_eq!(
            registry.resolve_ticket(lookup(), now).await.unwrap().kind,
            ShortTicketKind::FriendInvite
        );

        // N1: a publisher whose raw clock is two hours fast: its packet is
        // dated two hours ahead and its ticket expires two hours late, and it
        // still resolves at once for a resolver on time.
        let fast = now + 2 * 60 * 60 * 1_000;
        let fast_chunks = seal_permanent_ticket(
            &code,
            &secret,
            &publisher,
            CodeSubject::None,
            &ShortTicket {
                kind: ShortTicketKind::FriendInvite,
                ticket: b"invite",
                label: None,
                expires_at_ms: Some(fast + LOOKUP_TICKET_LIFETIME_MS),
                friend_request_work_bits: 0,
            },
            fast,
            &mut OsEntropy,
        )
        .unwrap();
        let fast_packet = forged_packet(
            &seed,
            &fast_chunks[0],
            iroh_dns::pkarr::Timestamp::from_micros(fast * 1_000),
        );
        let empty = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&empty, &theirs]);
        theirs.store(&fast_packet);
        assert!(registry.resolve_ticket(lookup(), now).await.is_ok());

        // An unsigned retirement (the old one-byte record) is ignored.
        let unsigned = short_code_packet(&seed, &[0]).unwrap();
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        theirs.store(&unsigned);
        assert!(registry.resolve_ticket(lookup(), now).await.is_ok());

        // N2: a signed retirement wins over any ticket, whichever relay holds
        // which and even one that expires later (the fast publisher's), and
        // reads as no record.
        let retirement = seal_retirement(
            &code,
            &secret,
            &publisher,
            CodeSubject::None,
            now + 1,
            &mut OsEntropy,
        )
        .unwrap();
        let retired = short_code_packet(&seed, &retirement[0]).unwrap();
        for (first, second) in [
            (&ticket, &retired),
            (&retired, &ticket),
            (&fast_packet, &retired),
            (&retired, &fast_packet),
        ] {
            let ours = FakeRelay::new(Health::Up);
            let theirs = FakeRelay::new(Health::Up);
            let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
            ours.store(first);
            theirs.store(second);
            assert_eq!(
                registry.resolve_ticket(lookup(), now).await.unwrap_err(),
                ShortCodeLookupError::NotFound
            );
        }
        let memory = MemoryShortCodeRegistry::default();
        memory.publish(&seed, &retirement[0]).await.unwrap();
        assert_eq!(
            memory.resolve_ticket(lookup(), now).await.unwrap_err(),
            ShortCodeLookupError::NotFound
        );
    }

    #[tokio::test]
    async fn a_lookup_finds_no_record_only_when_every_relay_answered_none() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        assert_eq!(registry.resolve(&seed(8)).await.unwrap(), None);

        // A relay that did not answer may hold the record.
        ours.set_health(Health::Down);
        assert_eq!(
            registry.resolve(&seed(8)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        ours.set_health(Health::Up);
        theirs.set_health(Health::Down);
        assert_eq!(
            registry.resolve(&seed(8)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
    }

    /// The MEDIUM finding: a future-dated packet cannot pin a code record. A
    /// holder who dates a valid ticket far ahead loses to the publisher's
    /// honest ticket on another relay, and a future-dated packet is refused
    /// when someone tries to publish it.
    #[tokio::test]
    async fn a_future_dated_packet_cannot_pin_a_code_record() {
        use hub_crypto::{
            LOOKUP_TICKET_LIFETIME_MS, OsEntropy, PermanentCode, ShortCodePublisher, ShortTicket,
            ShortTicketKind, seal_permanent_ticket,
        };
        let now = hub_core::time::unix_now_ms_saturating();
        let publisher = ShortCodePublisher::generate(&mut OsEntropy).unwrap();
        let secret = [0x51; 16];
        let code = PermanentCode::bind(&publisher.public_key(), &secret, CodeSubject::None);
        let sealed = |bytes: &[u8], expiry: u64| {
            seal_permanent_ticket(
                &code,
                &secret,
                &publisher,
                CodeSubject::None,
                &ShortTicket {
                    kind: ShortTicketKind::FriendInvite,
                    ticket: bytes,
                    label: None,
                    expires_at_ms: Some(expiry),
                    friend_request_work_bits: 0,
                },
                now,
                &mut OsEntropy,
            )
            .unwrap()
        };
        let honest = sealed(b"honest", now + LOOKUP_TICKET_LIFETIME_MS / 2);
        // The attacker also has the publisher seed and signs a ticket that
        // would otherwise win on its later signed expiry.
        let attacker = sealed(b"attacker", now + LOOKUP_TICKET_LIFETIME_MS - 1_000);
        let seed = code.record_seed(0);
        let honest_packet = short_code_packet(&seed, &honest[0]).unwrap();
        let future_packet = forged_packet(
            &seed,
            &attacker[0],
            iroh_dns::pkarr::Timestamp::from_micros((now + 365 * 86_400_000) * 1_000),
        );
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);
        ours.store(&honest_packet);
        theirs.store(&future_packet);
        let opened = registry
            .resolve_ticket(ShortCodeLookup::Permanent(&code), now)
            .await
            .unwrap();
        assert_eq!(opened.ticket, b"honest");

        let refuses = PkarrShortCodeRegistry::over_simulated(&[&FakeRelay::new(Health::Up)]);
        assert_eq!(
            refuses
                .publish_packet(future_packet.as_bytes())
                .await
                .unwrap_err(),
            ShortCodeRegistryError::Corrupt
        );
    }

    /// The DHT as the last store: a publish that a relay took never waits
    /// for it, and a lookup still finds a record only it holds.
    #[tokio::test(start_paused = true)]
    async fn a_slow_store_delays_no_publish_and_still_serves_a_lookup() {
        let ours = FakeRelay::new(Health::Up);
        let dht = FakeRelay::new(Health::Silent);
        let mut registry = PkarrShortCodeRegistry::over_simulated(&[&ours]);
        let mut slow = RegistryRelay::new(
            "dht".to_owned(),
            Arc::clone(&dht) as Arc<dyn PkarrRelay>,
            Arc::new(WritePacer::new()),
        );
        slow.background = true;
        registry.relays.push(slow);

        let started = tokio::time::Instant::now();
        let report = registry.publish(&seed(20), b"fast").await.unwrap();
        assert_eq!(report, ShortCodePublishReport::default());
        assert!(started.elapsed() < Duration::from_secs(1));

        ours.set_health(Health::Down);
        dht.set_health(Health::Up);
        dht.store(&short_code_packet(&seed(21), b"there").unwrap());
        assert_eq!(
            registry.resolve(&seed(21)).await.unwrap(),
            Some(b"there".to_vec())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_relay_is_bounded_and_never_stalls_the_other() {
        let ours = FakeRelay::new(Health::Silent);
        let theirs = FakeRelay::new(Health::Up);
        theirs.store(&short_code_packet(&seed(9), b"there").unwrap());
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        // A found record waits for the silent relay only the grace.
        let started = tokio::time::Instant::now();
        assert_eq!(
            registry.resolve(&seed(9)).await.unwrap(),
            Some(b"there".to_vec())
        );
        assert!(
            started.elapsed() >= RESOLVE_GRACE,
            "{:?}",
            started.elapsed()
        );
        assert!(
            started.elapsed() < 2 * RESOLVE_GRACE,
            "{:?}",
            started.elapsed()
        );

        // review R3-A-01: the publish returns once the healthy relay took the
        // record, not after the silent one's timeout, which runs out in the
        // background.
        let started = tokio::time::Instant::now();
        let report = registry.publish(&seed(9), b"fresh").await.unwrap();
        assert_eq!(report, ShortCodePublishReport::default());
        assert_eq!(
            started.elapsed(),
            Duration::ZERO,
            "no simulated time waited"
        );
        assert_eq!(
            short_code_payload(&theirs.holds(&seed(9)).unwrap()).unwrap(),
            b"fresh"
        );

        // Two silent relays wait together, not one after the other.
        theirs.set_health(Health::Silent);
        let started = tokio::time::Instant::now();
        assert_eq!(
            registry.publish(&seed(9), b"lost").await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        assert!(is_one_timeout(started.elapsed()));
        let started = tokio::time::Instant::now();
        assert_eq!(
            registry.resolve(&seed(9)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        assert!(is_one_timeout(started.elapsed()));
    }

    /// A short code's records at our relay alone, rate limited as
    /// iroh-dns-server is: the first two go at once and the rest one per
    /// refill, and the relay never has to answer "too many requests".
    #[tokio::test(start_paused = true)]
    async fn a_codes_records_go_out_as_the_relay_takes_them() {
        let ours = FakeRelay::limited();
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours]);
        let seeds = [seed(20), seed(21), seed(22), seed(23)];

        let started = tokio::time::Instant::now();
        let returned = publish_code(&registry, &seeds).await;
        assert_eq!(ours.refusals(), 0);
        for seed in &seeds {
            assert!(ours.holds(seed).is_some());
        }
        let taken: Vec<_> = ours.taken().iter().map(|(_, at)| *at - started).collect();
        assert_eq!(taken[..2], [Duration::ZERO, Duration::ZERO]);
        for pair in taken.windows(2).skip(1) {
            assert!(pair[1] - pair[0] >= RELAY_WRITE_REFILL, "{taken:?}");
        }
        // Each publish returned once the relay held its record.
        for (returned, taken) in returned.iter().zip(ours.taken()) {
            assert!(*returned >= taken.1);
        }
        assert!(
            started.elapsed() < 3 * WRITE_TURN,
            "{:?}",
            started.elapsed()
        );
    }

    /// Records someone waits for go before the ones already in line, and two of them at once
    /// although the burst is spent; the rate over time stays what it was.
    #[tokio::test(start_paused = true)]
    async fn a_code_someone_waits_for_goes_before_the_line() {
        let ours = FakeRelay::new(Health::Up);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours]);
        let started = tokio::time::Instant::now();
        let line = tokio::spawn({
            let registry = registry.clone();
            async move { publish_code(&registry, &[seed(40), seed(41), seed(42), seed(43)]).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(ours.taken().len(), 2, "the burst is spent and a line waits");

        super::awaited(publish_code(&registry, &[seed(44), seed(45)])).await;
        assert_eq!(started.elapsed(), Duration::from_millis(100));
        super::awaited(publish_code(&registry, &[seed(46)])).await;
        assert!(ours.holds(&seed(46)).is_some());
        assert!(ours.holds(&seed(42)).is_none(), "the line still waits");

        line.await.unwrap();
        assert_eq!(ours.taken().len(), 7);
        assert!(started.elapsed() >= 5 * WRITE_TURN);
        assert!(started.elapsed() < 6 * WRITE_TURN);
    }

    /// One that is given up on while it waits holds nobody up.
    #[tokio::test(start_paused = true)]
    async fn a_dropped_wait_lets_the_line_go_on() {
        let pacer = WritePacer::new();
        for _ in 0..4 {
            pacer.awaited_turn().await;
        }
        let waited = tokio::time::timeout(Duration::from_millis(10), pacer.awaited_turn()).await;
        assert!(waited.is_err());
        tokio::time::timeout(5 * WRITE_TURN, pacer.turn())
            .await
            .expect("the line goes on");
    }

    /// Another writer behind the same address spent the budget: the first
    /// record is refused once and waits in the line, and the code's other
    /// records follow at the relay's pace without another refusal.
    #[tokio::test(start_paused = true)]
    async fn a_line_after_too_many_requests_drains() {
        let ours = FakeRelay::limited();
        ours.spend_budget();
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours]);
        let seeds = [seed(24), seed(25), seed(26), seed(27)];

        let started = tokio::time::Instant::now();
        publish_code(&registry, &seeds).await;
        assert_eq!(ours.refusals(), 1);
        for seed in &seeds {
            assert!(ours.holds(seed).is_some());
        }
        assert!(
            started.elapsed() < 5 * WRITE_TURN,
            "{:?}",
            started.elapsed()
        );
    }

    /// Three devices behind one address publish a code each at once, each
    /// pacing only its own writes: the relay refuses them often, yet every
    /// line drains well within its patience.
    #[tokio::test(start_paused = true)]
    async fn a_household_behind_one_address_gets_every_record_in() {
        let ours = FakeRelay::limited();
        let devices: Vec<_> = (0..3)
            .map(|_| PkarrShortCodeRegistry::over_simulated(&[&ours]))
            .collect();
        let codes: Vec<Vec<[u8; 32]>> = (0..3_u8)
            .map(|device| (0..4).map(|index| seed(30 + device * 4 + index)).collect())
            .collect();

        let started = tokio::time::Instant::now();
        join_all(
            devices
                .iter()
                .zip(&codes)
                .map(|(registry, seeds)| publish_code(registry, seeds)),
        )
        .await;
        assert!(ours.refusals() > 0);
        for seed in codes.iter().flatten() {
            assert!(ours.holds(seed).is_some());
        }
        assert!(
            started.elapsed() < RATE_LIMIT_PATIENCE,
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_limited_relay_takes_the_record_later_without_delaying_the_publish() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Up);
        ours.rate_limit(1);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        let started = tokio::time::Instant::now();
        let report = registry.publish(&seed(11), b"soon").await.unwrap();
        // The rate-limited relay is not counted as failed, and nobody waited.
        assert_eq!(report, ShortCodePublishReport::default());
        assert!(started.elapsed() < RELAY_WRITE_REFILL);
        assert!(ours.holds(&seed(11)).is_none());
        assert!(theirs.holds(&seed(11)).is_some());

        tokio::time::sleep(WRITE_TURN + Duration::from_millis(1)).await;
        assert_eq!(
            short_code_payload(&ours.holds(&seed(11)).unwrap()).unwrap(),
            b"soon"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_only_a_rate_limited_relay_the_publish_waits_for_its_line() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Down);
        ours.rate_limit(1);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        let started = tokio::time::Instant::now();
        let report = registry.publish(&seed(15), b"later").await.unwrap();
        assert_eq!(report.failed_relays, vec!["relay 1".to_owned()]);
        assert!(started.elapsed() >= RELAY_WRITE_REFILL);
        assert!(started.elapsed() < 2 * WRITE_TURN);
        assert!(ours.holds(&seed(15)).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_relay_that_stays_rate_limited_is_given_up_on() {
        let ours = FakeRelay::new(Health::Up);
        let theirs = FakeRelay::new(Health::Down);
        ours.rate_limit(usize::MAX);
        let registry = PkarrShortCodeRegistry::over_simulated(&[&ours, &theirs]);

        let started = tokio::time::Instant::now();
        assert_eq!(
            registry.publish(&seed(16), b"never").await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        assert!(started.elapsed() >= RATE_LIMIT_PATIENCE - WRITE_TURN);
        assert!(started.elapsed() <= RATE_LIMIT_PATIENCE);
        assert!(ours.holds(&seed(16)).is_none());
    }

    /// The real HTTP client against a server that answers every request
    /// "429 Too Many Requests": the relay is put in line, not counted failed.
    #[tokio::test]
    async fn the_http_relay_reads_too_many_requests_as_a_rate_limit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let limited: Url = format!("http://{}/pkarr", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0_u8; 4096];
                    let _ = stream.read(&mut request).await;
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        )
                        .await;
                });
            }
        });
        let live = iroh::test_utils::DnsPkarrServer::run().await.unwrap();
        let endpoint = crate::EndpointConfig::new(
            SecretKey::from_bytes(&[0xa6; 32]),
            crate::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();

        let registry =
            PkarrShortCodeRegistry::with_relays(&endpoint, &[limited, live.pkarr_url().clone()])
                .unwrap();
        let started = std::time::Instant::now();
        let report = registry.publish(&seed(17), b"over http").await.unwrap();
        assert_eq!(report, ShortCodePublishReport::default());
        assert!(started.elapsed() < RELAY_WRITE_REFILL);
        endpoint.close().await;
    }

    /// The operator's real pkarr relay (or the one in `HUB_PKARR_PROBE_URL`),
    /// rate limited as iroh-dns-server is: the four records of one short code,
    /// published back to back with no other relay, all land and read back.
    /// Real network, run by hand: `cargo test -p hub-net --lib
    /// a_real_rate_limited_relay_takes_a_whole_code -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "real network: writes four records to the operator's pkarr relay"]
    async fn a_real_rate_limited_relay_takes_a_whole_code() {
        let url: Url = std::env::var("HUB_PKARR_PROBE_URL")
            .unwrap_or_else(|_| crate::relays::BUNDLED_PKARR_RELAY_URLS[0].to_owned())
            .parse()
            .unwrap();
        let endpoint = crate::EndpointConfig::new(
            SecretKey::from_bytes(&[0xa7; 32]),
            crate::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let registry = PkarrShortCodeRegistry::with_relays(&endpoint, &[url]).unwrap();
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .to_le_bytes();
        let seeds: Vec<[u8; 32]> = (0..4_u8)
            .map(|index| {
                let mut seed = [index; 32];
                seed[..nonce.len()].copy_from_slice(&nonce);
                seed
            })
            .collect();
        let payload = vec![0x5a_u8; SHORT_CODE_CHUNK_BYTES];

        let started = std::time::Instant::now();
        for seed in &seeds {
            let report = registry.publish(seed, &payload).await.unwrap();
            assert!(report.failed_relays.is_empty());
            eprintln!("record published at {:?}", started.elapsed());
        }
        for seed in &seeds {
            assert_eq!(registry.resolve(seed).await.unwrap(), Some(payload.clone()));
        }
        endpoint.close().await;
    }

    /// The real HTTP client against local pkarr servers: iroh's test servers
    /// take a publish and answer no lookup.
    #[tokio::test]
    async fn the_http_relays_tell_a_dead_relay_from_one_that_holds_no_record() {
        let first = iroh::test_utils::DnsPkarrServer::run().await.unwrap();
        let second = iroh::test_utils::DnsPkarrServer::run().await.unwrap();
        // A port nothing listens on: the connection is refused.
        let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dead: Url = format!("http://127.0.0.1:{closed_port}/pkarr")
            .parse()
            .unwrap();
        let relays = [
            first.pkarr_url().clone(),
            dead.clone(),
            second.pkarr_url().clone(),
        ];
        let endpoint = crate::EndpointConfig::new(
            SecretKey::from_bytes(&[0xa5; 32]),
            crate::EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();

        // A live server takes the record. The publish returns at once then, so
        // the dead one is named only if it failed by that time, and never a
        // live one.
        let registry = PkarrShortCodeRegistry::with_relays(&endpoint, &relays).unwrap();
        let report = registry.publish(&seed(10), b"over http").await.unwrap();
        assert!(
            report
                .failed_relays
                .iter()
                .all(|url| *url == dead.to_string()),
            "{report:?}"
        );

        // Iroh's PUT-only fixture answers GET with 405, an unavailable read,
        // rather than the registry's missing-record 404. Do not mask outages.
        let live = PkarrShortCodeRegistry::with_relays(&endpoint, &relays[..1]).unwrap();
        assert_eq!(
            live.resolve(&seed(10)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        let down = PkarrShortCodeRegistry::with_relays(&endpoint, &relays[1..2]).unwrap();
        assert_eq!(
            down.resolve(&seed(10)).await.unwrap_err(),
            ShortCodeRegistryError::Unreachable
        );
        // Exercise the real client's wrapped typed HTTP errors and signed
        // payloads. Neither an outage nor throttling is a missing code.
        async fn response_relay(status: u16, body: Vec<u8>) -> (Url, tokio::task::JoinHandle<()>) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/pkarr", listener.local_addr().unwrap())
                .parse()
                .unwrap();
            let task = tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    // The request's head, over as many reads as it takes; a GET has no body.
                    let mut request = Vec::new();
                    let mut chunk = [0_u8; 4096];
                    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                        let read = stream.read(&mut chunk).await.unwrap();
                        if read == 0 {
                            break;
                        }
                        request.extend_from_slice(&chunk[..read]);
                    }
                    let header = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(header.as_bytes()).await.unwrap();
                    stream.write_all(&body).await.unwrap();
                }
            });
            (url, task)
        }
        let (missing, missing_task) = response_relay(404, vec![]).await;
        let absent =
            PkarrShortCodeRegistry::with_relays(&endpoint, std::slice::from_ref(&missing)).unwrap();
        assert_eq!(absent.resolve(&seed(10)).await.unwrap(), None);
        let (limited, limited_task) = response_relay(429, vec![]).await;
        let (broken, broken_task) = response_relay(500, vec![]).await;
        let (unavailable, unavailable_task) = response_relay(503, vec![]).await;
        let (valid, valid_task) = response_relay(
            200,
            short_code_packet(&seed(10), b"still available")
                .unwrap()
                .to_relay_payload(),
        )
        .await;
        for (urls, expected) in [
            (vec![missing.clone(), missing.clone()], Ok(None)),
            (
                vec![missing.clone(), unavailable.clone()],
                Err(ShortCodeRegistryError::Unreachable),
            ),
            (
                vec![limited, unavailable.clone()],
                Err(ShortCodeRegistryError::Unreachable),
            ),
            (
                vec![broken, unavailable.clone()],
                Err(ShortCodeRegistryError::Unreachable),
            ),
            (
                vec![valid, unavailable],
                Ok(Some(b"still available".to_vec())),
            ),
        ] {
            let registry = PkarrShortCodeRegistry::with_relays(&endpoint, &urls).unwrap();
            assert_eq!(registry.resolve(&seed(10)).await, expected, "{urls:?}");
        }
        for task in [
            missing_task,
            limited_task,
            broken_task,
            unavailable_task,
            valid_task,
        ] {
            task.abort();
            let _ = task.await;
        }
        assert!(PkarrShortCodeRegistry::with_relays(&endpoint, &[]).is_err());
        endpoint.close().await;
    }
}
