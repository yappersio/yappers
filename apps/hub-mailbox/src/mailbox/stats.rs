//! In-memory aggregate counters and per-period unique sketches for the local stats endpoint.
//!
//! No counter here contains a message body, address, endpoint, allocation,
//! inbox or copy identity. The only identifier-shaped values are salted,
//! in-memory HyperLogLog hashes and a bounded delivery-age map keyed by copy
//! identity; neither is written by this service.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::mailbox::inbox::AckEntry;
use hub_mailbox_store::StoreError;
use hub_net::SourceAddress;
use hub_ops_stats::{
    CoarseAddress, CounterKind, CounterSample, CountryCounts, CountrySample, GeoIp, StatsSnapshot,
    UniqueSeries, UniqueSnapshot,
};
use tokio::sync::mpsc;

use super::protocol::{Operation, Outcome};

const MAX_TRACKED_DELIVERIES: usize = 100_000;
const DELAY_BUCKETS: [(u64, &str); 6] = [
    (100, "mailbox.delivery.delay_ms.le_100"),
    (1_000, "mailbox.delivery.delay_ms.le_1000"),
    (10_000, "mailbox.delivery.delay_ms.le_10000"),
    (60_000, "mailbox.delivery.delay_ms.le_60000"),
    (600_000, "mailbox.delivery.delay_ms.le_600000"),
    (u64::MAX, "mailbox.delivery.delay_ms.gt_600000"),
];

/// The request shape that needs an after-outcome observation.
#[derive(Clone, Debug)]
pub(super) enum Observation {
    /// A sealed copy submission; the copy identity never leaves memory.
    Put {
        /// Copy identity, filled from the blocking scope pass instead of a
        /// second body decode on the async handler.
        copy: Option<[u8; 32]>,
        /// Request arrival time in Unix milliseconds.
        seen_ms: i64,
    },
    /// A nonconsuming body read.
    Get,
    /// An inbox poll.
    Pending,
    /// Acknowledgments that end an accepted copy's queue time.
    Ack(Vec<[u8; 32]>),
    /// A public or invitation request admission.
    Request,
    /// Any other request.
    Other,
}

impl Observation {
    pub(super) fn of(operation: &Operation) -> Self {
        match operation {
            Operation::Put(_) => Self::Put {
                copy: None,
                seen_ms: now_ms(),
            },
            Operation::Get(_) => Self::Get,
            Operation::Pending(_) => Self::Pending,
            Operation::Ack(body) => Self::Ack(
                body.entries
                    .as_slice()
                    .iter()
                    .filter_map(|entry| entry.decode().ok())
                    .map(|entry: AckEntry| *entry.copy_id.as_bytes())
                    .collect(),
            ),
            Operation::Request(_) => Self::Request,
            _ => Self::Other,
        }
    }

    pub(super) fn with_copy(mut self, copy: [u8; 32]) -> Self {
        if let Self::Put { copy: current, .. } = &mut self {
            *current = Some(copy);
        }
        self
    }
}

struct CountryState {
    geoip: Arc<GeoIp>,
    counts: CountryCounts,
}

/// Mailbox aggregate state shared by every request.
pub struct MailboxStats {
    enabled: bool,
    started_at_ms: i64,
    accepted: AtomicU64,
    delivered: AtomicU64,
    expired: AtomicU64,
    polls: AtomicU64,
    requests_accepted: AtomicU64,
    refused_busy: AtomicU64,
    refused_clock: AtomicU64,
    refused_capacity: AtomicU64,
    refused_auth: AtomicU64,
    refused_malformed: AtomicU64,
    refused_work: AtomicU64,
    refused_other: AtomicU64,
    error_storage: AtomicU64,
    error_busy: AtomicU64,
    error_auth: AtomicU64,
    error_malformed: AtomicU64,
    error_clock: AtomicU64,
    error_other: AtomicU64,
    error_decode: AtomicU64,
    error_binding: AtomicU64,
    delay: [AtomicU64; 6],
    delay_unknown: AtomicU64,
    unique_inboxes: Arc<UniqueSeries>,
    inbox_tx: Option<mpsc::Sender<[u8; 32]>>,
    inbox_rx: Mutex<Option<mpsc::Receiver<[u8; 32]>>>,
    countries: Option<CountryState>,
    accepted_at: Mutex<BTreeMap<[u8; 32], i64>>,
    #[cfg(test)]
    unique_enqueued: AtomicU64,
}

impl MailboxStats {
    /// Creates counters only when the loopback listener is enabled.
    #[must_use]
    pub fn new(geoip: Option<Arc<GeoIp>>, enabled: bool) -> Self {
        let (inbox_tx, inbox_rx) = if enabled {
            let (tx, rx) = mpsc::channel(4_096);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        Self {
            enabled,
            started_at_ms: now_ms(),
            accepted: AtomicU64::new(0),
            delivered: AtomicU64::new(0),
            expired: AtomicU64::new(0),
            polls: AtomicU64::new(0),
            requests_accepted: AtomicU64::new(0),
            refused_busy: AtomicU64::new(0),
            refused_clock: AtomicU64::new(0),
            refused_capacity: AtomicU64::new(0),
            refused_auth: AtomicU64::new(0),
            refused_malformed: AtomicU64::new(0),
            refused_work: AtomicU64::new(0),
            refused_other: AtomicU64::new(0),
            error_storage: AtomicU64::new(0),
            error_busy: AtomicU64::new(0),
            error_auth: AtomicU64::new(0),
            error_malformed: AtomicU64::new(0),
            error_clock: AtomicU64::new(0),
            error_other: AtomicU64::new(0),
            error_decode: AtomicU64::new(0),
            error_binding: AtomicU64::new(0),
            delay: std::array::from_fn(|_| AtomicU64::new(0)),
            delay_unknown: AtomicU64::new(0),
            unique_inboxes: Arc::new(UniqueSeries::new("mailbox.unique.inboxes")),
            inbox_tx,
            inbox_rx: Mutex::new(inbox_rx),
            countries: geoip.map(|geoip| CountryState {
                geoip,
                counts: CountryCounts::default(),
            }),
            accepted_at: Mutex::new(BTreeMap::new()),
            #[cfg(test)]
            unique_enqueued: AtomicU64::new(0),
        }
    }

    /// Whether the loopback listener enabled request observations.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Starts the off-request-path unique worker and period timer.
    pub fn start_worker(self: &Arc<Self>) {
        let receiver = self
            .inbox_rx
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take());
        let Some(mut receiver) = receiver else {
            return;
        };
        let unique = Arc::clone(&self.unique_inboxes);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    Some(allocation) = receiver.recv() => {
                        unique.observe(now_ms(), &allocation);
                    }
                    _ = tick.tick() => {
                        unique.rotate(now_ms());
                    }
                }
            }
        });
    }

    /// Counts one admitted request's source prefix; the address is dropped here.
    pub fn observe_source(&self, source: SourceAddress) {
        if !self.enabled {
            return;
        }
        let Some(countries) = &self.countries else {
            return;
        };
        let coarse = match source {
            SourceAddress::V4(octets) => Some(CoarseAddress::V4(octets)),
            SourceAddress::V4Host([a, b, c, _]) => Some(CoarseAddress::V4([a, b, c])),
            SourceAddress::V6(octets) => Some(CoarseAddress::V6(octets)),
            SourceAddress::Relayed => None,
        };
        let country = coarse
            .and_then(|address| countries.geoip.lookup(address))
            .map(str::to_owned)
            .unwrap_or_else(|| "other".to_owned());
        countries.counts.add(&country);
    }

    /// Queues one allocation for the salted day/week/month sketches.
    ///
    /// The request path only performs a non-blocking channel send; the hashes
    /// and the sketch lock stay on the stats worker.
    pub fn observe_inbox(&self, allocation: &[u8; 32]) {
        let Some(sender) = &self.inbox_tx else {
            return;
        };
        if sender.try_send(*allocation).is_ok() {
            #[cfg(test)]
            self.unique_enqueued.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Counts a request before work starts.
    pub(super) fn observe_request(&self, operation: &Operation) -> Observation {
        if !self.enabled {
            return Observation::Other;
        }
        let observation = Observation::of(operation);
        if matches!(observation, Observation::Pending) {
            self.polls.fetch_add(1, Ordering::Relaxed);
        }
        observation
    }

    /// Records a completed request's aggregate effect.
    pub(super) fn record_outcome(
        &self,
        observation: &Observation,
        result: &Result<Outcome, StoreError>,
    ) {
        if !self.enabled {
            return;
        }
        match result {
            Err(error) => self.store_error(error),
            Ok(outcome) => match observation {
                Observation::Put {
                    copy: Some(copy),
                    seen_ms,
                } => {
                    self.accepted.fetch_add(1, Ordering::Relaxed);
                    if let Ok(mut accepted) = self.accepted_at.lock() {
                        if accepted.len() >= MAX_TRACKED_DELIVERIES {
                            accepted.pop_first();
                        }
                        accepted.insert(*copy, *seen_ms);
                    }
                }
                Observation::Get => {
                    for copy in &outcome.delivered {
                        self.delivered.fetch_add(1, Ordering::Relaxed);
                        self.record_delay(*copy);
                    }
                }
                Observation::Ack(copies) => {
                    if let Ok(mut accepted) = self.accepted_at.lock() {
                        for copy in copies {
                            accepted.remove(copy);
                        }
                    }
                }
                Observation::Request => {
                    self.requests_accepted.fetch_add(1, Ordering::Relaxed);
                }
                Observation::Put { copy: None, .. } | Observation::Pending | Observation::Other => {
                }
            },
        }
    }

    /// Counts resident copies removed by the store's expiry sweep.
    pub fn add_expired(&self, count: usize) {
        if self.enabled {
            self.expired
                .fetch_add(u64::try_from(count).unwrap_or(u64::MAX), Ordering::Relaxed);
        }
    }

    /// Counts an admission refusal by reason.
    pub fn refused(&self, error: &StoreError) {
        if !self.enabled {
            return;
        }
        let counter = match error {
            StoreError::RetryLater => &self.refused_busy,
            StoreError::Clock => &self.refused_clock,
            StoreError::Quota | StoreError::Full => &self.refused_capacity,
            StoreError::Auth
            | StoreError::Denied
            | StoreError::AccountNotAllowed
            | StoreError::AllocationClosed => &self.refused_auth,
            StoreError::Malformed | StoreError::Canonical(_) | StoreError::Unsupported => {
                &self.refused_malformed
            }
            StoreError::WorkRequired => &self.refused_work,
            _ => &self.refused_other,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a store or transport error by kind.
    pub fn store_error(&self, error: &StoreError) {
        if !self.enabled {
            return;
        }
        let counter = match error {
            StoreError::RetryLater => &self.error_busy,
            StoreError::Clock => &self.error_clock,
            StoreError::Auth
            | StoreError::Denied
            | StoreError::AccountNotAllowed
            | StoreError::AllocationClosed => &self.error_auth,
            StoreError::Malformed | StoreError::Canonical(_) | StoreError::Unsupported => {
                &self.error_malformed
            }
            StoreError::Database(_)
            | StoreError::Transaction(_)
            | StoreError::Table(_)
            | StoreError::Storage(_)
            | StoreError::Commit(_)
            | StoreError::Compaction(_)
            | StoreError::Durability(_)
            | StoreError::Io(_)
            | StoreError::Poisoned => &self.error_storage,
            _ => &self.error_other,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a protocol decode or binding failure.
    pub fn request_error(&self, kind: &'static str) {
        if !self.enabled {
            return;
        }
        match kind {
            "decode" => self.error_decode.fetch_add(1, Ordering::Relaxed),
            _ => self.error_binding.fetch_add(1, Ordering::Relaxed),
        };
    }

    /// Builds the counter portion of a snapshot.
    #[must_use]
    pub(super) fn counters(&self) -> Vec<CounterSample> {
        let mut counters = vec![
            counter("mailbox.items.accepted", "items", &self.accepted),
            counter("mailbox.items.delivered", "items", &self.delivered),
            counter("mailbox.items.expired", "items", &self.expired),
            counter("mailbox.inbox.polls", "polls", &self.polls),
            counter(
                "mailbox.requests.accepted",
                "requests",
                &self.requests_accepted,
            ),
            counter(
                "mailbox.admission.refused.busy",
                "requests",
                &self.refused_busy,
            ),
            counter(
                "mailbox.admission.refused.clock",
                "requests",
                &self.refused_clock,
            ),
            counter(
                "mailbox.admission.refused.capacity",
                "requests",
                &self.refused_capacity,
            ),
            counter(
                "mailbox.admission.refused.auth",
                "requests",
                &self.refused_auth,
            ),
            counter(
                "mailbox.admission.refused.malformed",
                "requests",
                &self.refused_malformed,
            ),
            counter(
                "mailbox.admission.refused.work",
                "requests",
                &self.refused_work,
            ),
            counter(
                "mailbox.admission.refused.other",
                "requests",
                &self.refused_other,
            ),
            counter("mailbox.errors.storage", "errors", &self.error_storage),
            counter("mailbox.errors.busy", "errors", &self.error_busy),
            counter("mailbox.errors.auth", "errors", &self.error_auth),
            counter("mailbox.errors.malformed", "errors", &self.error_malformed),
            counter("mailbox.errors.clock", "errors", &self.error_clock),
            counter("mailbox.errors.other", "errors", &self.error_other),
            counter("mailbox.errors.decode", "errors", &self.error_decode),
            counter("mailbox.errors.binding", "errors", &self.error_binding),
            counter(
                "mailbox.delivery.delay_ms.unknown",
                "items",
                &self.delay_unknown,
            ),
        ];
        for (index, (_, name)) in DELAY_BUCKETS.iter().enumerate() {
            if let Some(value) = self.delay.get(index) {
                counters.push(counter(name, "items", value));
            }
        }
        counters
    }

    /// Finalized and live unique estimates.
    #[must_use]
    pub(super) fn unique(&self, now_ms: i64) -> UniqueSnapshot {
        self.unique_inboxes.snapshot(now_ms)
    }

    /// Coarse country counts after the minimum threshold.
    #[must_use]
    pub(super) fn countries(&self) -> Vec<CountrySample> {
        self.countries
            .as_ref()
            .map(|countries| countries.counts.snapshot())
            .unwrap_or_default()
    }

    fn record_delay(&self, copy: [u8; 32]) {
        let Some(accepted) = self
            .accepted_at
            .lock()
            .ok()
            .and_then(|mut accepted| accepted.remove(&copy))
        else {
            self.delay_unknown.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let delay = u64::try_from(now_ms().saturating_sub(accepted)).unwrap_or(u64::MAX);
        let index = DELAY_BUCKETS
            .iter()
            .position(|(limit, _)| delay <= *limit)
            .unwrap_or(DELAY_BUCKETS.len().saturating_sub(1));
        if let Some(bucket) = self.delay.get(index) {
            bucket.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn counter(name: &str, unit: &str, value: &AtomicU64) -> CounterSample {
    CounterSample::new(
        name,
        unit,
        CounterKind::Counter,
        value.load(Ordering::Relaxed),
    )
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

pub(super) fn snapshot(
    service: &super::Service,
    store: Option<hub_mailbox_store::Statistics>,
) -> StatsSnapshot {
    let now = now_ms();
    let stats = &service.shared.stats;
    let mut snapshot = StatsSnapshot::new("mailbox", now);
    snapshot.process_start_ms = stats.started_at_ms;
    snapshot.counters = stats.counters();
    if let Some(store) = store {
        snapshot.counters.push(CounterSample::new(
            "mailbox.items.stored",
            "items",
            CounterKind::Gauge,
            store.resident_items,
        ));
        snapshot.counters.push(CounterSample::new(
            "mailbox.bytes.stored",
            "bytes",
            CounterKind::Gauge,
            store.resident_bytes,
        ));
    }
    snapshot.unique = stats.unique(now);
    snapshot.countries = stats.countries();
    snapshot
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_snapshot_never_contains_an_allocation_or_copy_identity() {
        let stats = MailboxStats::new(None, true);
        let allocation = [0xab; 32];
        let copy = [0xcd; 32];
        stats.observe_inbox(&allocation);
        stats.record_outcome(
            &Observation::Put {
                copy: Some(copy),
                seen_ms: now_ms(),
            },
            &Ok(Outcome {
                frames: Vec::new(),
                actor: None,
                delivered: Vec::new(),
            }),
        );
        let mut snapshot = StatsSnapshot::new("mailbox", 1);
        snapshot.counters = stats.counters();
        snapshot.unique = stats.unique(1);
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(!json.contains(&data_encoding::HEXLOWER.encode(&allocation)));
        assert!(!json.contains(&data_encoding::HEXLOWER.encode(&copy)));
        assert!(!json.contains("abababab"));
        assert!(!json.contains("cdcdcdcd"));
    }

    #[test]
    fn refusals_are_counted_by_reason() {
        let stats = MailboxStats::new(None, true);
        stats.refused(&StoreError::RetryLater);
        stats.refused(&StoreError::Clock);
        stats.refused(&StoreError::Full);
        stats.refused(&StoreError::Malformed);
        stats.refused(&StoreError::WorkRequired);
        stats.refused(&StoreError::Auth);
        let value = |name: &str| {
            stats
                .counters()
                .into_iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap()
        };
        assert_eq!(value("mailbox.admission.refused.busy"), 1);
        assert_eq!(value("mailbox.admission.refused.clock"), 1);
        assert_eq!(value("mailbox.admission.refused.capacity"), 1);
        assert_eq!(value("mailbox.admission.refused.malformed"), 1);
        assert_eq!(value("mailbox.admission.refused.work"), 1);
        assert_eq!(value("mailbox.admission.refused.auth"), 1);
    }

    #[test]
    fn a_delivered_copy_lands_in_one_delay_bucket() {
        let stats = MailboxStats::new(None, true);
        let copy = [7; 32];
        stats
            .accepted_at
            .lock()
            .unwrap()
            .insert(copy, now_ms() - 2_000);
        stats.record_delay(copy);
        let value = |name: &str| {
            stats
                .counters()
                .into_iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap()
        };
        assert_eq!(value("mailbox.delivery.delay_ms.le_10000"), 1);
    }

    #[test]
    fn disabled_stats_do_not_touch_the_map_or_unique_queue() {
        let stats = MailboxStats::new(None, false);
        stats.observe_inbox(&[1; 32]);
        stats.record_outcome(
            &Observation::Put {
                copy: Some([2; 32]),
                seen_ms: now_ms(),
            },
            &Ok(Outcome {
                frames: Vec::new(),
                actor: None,
                delivered: Vec::new(),
            }),
        );
        assert!(stats.inbox_tx.is_none());
        assert_eq!(stats.accepted_at.lock().unwrap().len(), 0);
        assert_eq!(stats.unique_enqueued.load(Ordering::Relaxed), 0);
        let accepted = stats
            .counters()
            .into_iter()
            .find(|counter| counter.name == "mailbox.items.accepted")
            .map(|counter| counter.value)
            .unwrap();
        assert_eq!(accepted, 0);
    }

    #[test]
    fn put_observation_defers_the_copy_decode_to_the_blocking_scope_pass() {
        let copy = hub_core::mailbox::copy::Copy {
            header: hub_core::codec::CanonicalBytes::from_value(
                &hub_core::mailbox::copy::CopyHeader {
                    copy_id: hub_core::mailbox::ids::CopyId::from_bytes([9; 32]),
                    grant_id: hub_core::mailbox::ids::GrantId::from_bytes([1; 16]),
                    epoch: 1,
                    not_after: 100_000,
                    wake: hub_core::mailbox::copy::Wake::NONE,
                    size_class: hub_core::mailbox::copy::SizeClass::KIB_1,
                    ext: Default::default(),
                },
            )
            .unwrap(),
            enc: [0; 32],
            ciphertext: hub_core::bounded::BoundedBytes::new(vec![0; 1024]).unwrap(),
            ext: Default::default(),
        };
        let operation = Operation::Put(hub_core::mailbox::requests::Put {
            copy: hub_core::codec::CanonicalBytes::from_value(&copy).unwrap(),
            signature: hub_core::wire::Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        });
        assert!(matches!(
            Observation::of(&operation),
            Observation::Put { copy: None, .. }
        ));
    }

    #[test]
    fn get_outcome_delivers_ids_without_decoding_frames() {
        let stats = MailboxStats::new(None, true);
        let copy = [3; 32];
        stats
            .accepted_at
            .lock()
            .unwrap()
            .insert(copy, now_ms() - 500);
        stats.record_outcome(
            &Observation::Get,
            &Ok(Outcome {
                frames: Vec::new(),
                actor: None,
                delivered: vec![copy],
            }),
        );
        let value = |name: &str| {
            stats
                .counters()
                .into_iter()
                .find(|counter| counter.name == name)
                .map(|counter| counter.value)
                .unwrap()
        };
        assert_eq!(value("mailbox.items.delivered"), 1);
        assert_eq!(value("mailbox.delivery.delay_ms.le_1000"), 1);
    }
}
