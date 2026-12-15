//! `POST /v1/introduce`: a mailbox store's signed service description, which
//! lets the gateway take its wakes ([`trust`]). `POST /v1/wake`: checks a
//! mailbox's signed batch (signature, freshness, the store's trust, replay,
//! the store's budget), then opens each registration with the gateway key it
//! names, bound to that mailbox, and pushes it within the device's rate.
//! `GET /health` answers `ok`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    push::{
        MAX_PUSH_WAKE_BATCH_BODY_BYTES, PushWake, PushWakeBatchResponse, PushWakeBatchResponseExt,
        PushWakeClass, PushWakeResult, SignedPushWakeBatch,
    },
    wire::WireVersion,
};
use hub_crypto::push::{PushGatewaySecret, open_push_registration, verify_push_wake_batch};
use tokio::time::Instant;

mod admission;
mod trust;
use admission::{Admission, Tier};
use trust::{IntroduceError, StoreKey, Trust};
const WAKE_DEADLINE: Duration = Duration::from_secs(10);

use crate::{
    config::{LimitsSection, MailboxRate},
    limits::{Limiter, Rate, Replay, ReplayWindow},
    providers::{Pusher, push_target},
};

/// How far a batch's issue time may be from the gateway's clock.
const MAX_CLOCK_SKEW_MS: u64 = 60_000;
const REPLAY_WINDOW: Duration = Duration::from_secs(120);
/// Nonces the replay window holds before it evicts its oldest (see
/// [`ReplayWindow`]): nothing fresh is refused when it is full.
const REPLAY_CAPACITY: usize = 200_000;
/// One mailbox's share of the replay window; past it the mailbox's own oldest
/// nonce is evicted, never another mailbox's.
const REPLAY_PER_MAILBOX: usize = 25_000;
/// Introduced endpoints and store budgets each tier holds before its least
/// recently used is evicted; an evicted newcomer introduces itself again.
const INTRODUCTION_CAPACITY: usize = 200_000;
const STORE_CAPACITY: usize = 200_000;
/// Wakes all unproven stores may send together, a second and in a burst:
/// made-up stores are free, so this bounds how fast a flood of them can reach
/// the providers. Pinned and proven stores never draw from it; a flood can
/// only slow other newcomers' first wakes.
const NEWCOMER_INGRESS: Rate = Rate {
    per_second: 50.0,
    burst: 128.0,
};
/// Device-token buckets held before the one nearest to refilled is evicted.
const TOKEN_CAPACITY: usize = 1_000_000;
const CONTENT_TYPE: &str = "application/x-hub-postcard";

/// What the operator's `[mailboxes]` says of one endpoint.
#[derive(Clone, Copy, Debug)]
enum Pin {
    /// Served without an introduction, at its own rate.
    Rate([Rate; 1]),
    /// Refused before anything else.
    Blocked,
}

/// Who signed a batch, as far as its budget goes.
#[derive(Clone, Copy, Debug)]
enum Sender {
    Pinned([Rate; 1]),
    Store(StoreKey),
}

/// V2: a quarter of a device token's hourly wakes for one mailbox, at least one.
fn mailbox_share(per_hour: u32) -> u32 {
    (per_hour / 4).max(1)
}

pub struct Gateway {
    keys: Vec<PushGatewaySecret>,
    pusher: Arc<dyn Pusher>,
    pins: HashMap<IrohEndpointId, Pin>,
    message_rates: [Rate; 2],
    call_rates: [Rate; 2],
    /// 0.0.3 review V2: what one mailbox may spend of one device token's hourly budget.
    mailbox_message_rates: [Rate; 1],
    mailbox_call_rates: [Rate; 1],
    state: Mutex<Limits>,
    admission: Arc<Admission>,
    stats: Arc<crate::stats::PushStats>,
    /// Registrations opened so far, for the tests that count HPKE work.
    #[cfg(test)]
    opened: std::sync::atomic::AtomicUsize,
}

struct Limits {
    replay: ReplayWindow<IrohEndpointId>,
    /// Pinned mailboxes, one bucket each: sized to the pins, so never full.
    pinned: Limiter<IrohEndpointId>,
    /// Introductions and store budgets, in a proven and a newcomer tier.
    trust: Trust,
    /// Shared by unproven stores only.
    newcomer_ingress: Limiter<()>,
    tokens: Limiter<[u8; 32]>,
    /// V2: one bucket per (mailbox, token), so a mailbox holding a device's sealed
    /// registration (a hostile one the person once joined among them) cannot spend that
    /// device's whole budget and turn honest mailboxes' wakes into RETRY.
    mailbox_tokens: Limiter<[u8; 32]>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX))
}

impl Gateway {
    pub fn new(
        keys: Vec<PushGatewaySecret>,
        pusher: Arc<dyn Pusher>,
        limits: LimitsSection,
        mailboxes: &[(IrohEndpointId, MailboxRate)],
        stats_enabled: bool,
    ) -> Self {
        let pins: HashMap<_, _> = mailboxes
            .iter()
            .map(|(id, rate)| {
                let pin = if rate.block {
                    Pin::Blocked
                } else {
                    Pin::Rate([Rate {
                        per_second: f64::from(rate.per_second),
                        burst: f64::from(rate.burst),
                    }])
                };
                (*id, pin)
            })
            .collect();
        Self {
            keys,
            pusher,
            admission: Arc::new(Admission::default()),
            stats: Arc::new(crate::stats::PushStats::new(stats_enabled)),
            #[cfg(test)]
            opened: std::sync::atomic::AtomicUsize::new(0),
            message_rates: [
                Rate::spaced(Duration::from_millis(limits.message_spacing_ms)),
                Rate::per(limits.messages_per_hour, Duration::from_secs(3_600)),
            ],
            call_rates: [
                Rate::spaced(Duration::from_millis(limits.call_spacing_ms)),
                Rate::per(limits.calls_per_hour, Duration::from_secs(3_600)),
            ],
            mailbox_message_rates: [Rate::per(
                mailbox_share(limits.messages_per_hour),
                Duration::from_secs(3_600),
            )],
            mailbox_call_rates: [Rate::per(
                mailbox_share(limits.calls_per_hour),
                Duration::from_secs(3_600),
            )],
            state: Mutex::new(Limits {
                replay: ReplayWindow::new(REPLAY_WINDOW, REPLAY_CAPACITY, REPLAY_PER_MAILBOX),
                pinned: Limiter::new(pins.len().max(1)),
                trust: Trust::new(INTRODUCTION_CAPACITY, STORE_CAPACITY),
                newcomer_ingress: Limiter::new(1),
                tokens: Limiter::new(TOKEN_CAPACITY),
                mailbox_tokens: Limiter::new(TOKEN_CAPACITY),
            }),
            pins,
        }
    }

    fn limits(&self) -> std::sync::MutexGuard<'_, Limits> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The batch signer's budget, or the refusal for an endpoint the operator
    /// blocked or that has no live introduction.
    fn sender(
        &self,
        mailbox: IrohEndpointId,
        now_ms: u64,
    ) -> Result<Sender, (StatusCode, &'static str)> {
        match self.pins.get(&mailbox) {
            Some(Pin::Blocked) => Err((StatusCode::FORBIDDEN, "mailbox blocked")),
            Some(Pin::Rate(rates)) => Ok(Sender::Pinned(*rates)),
            None => match self.limits().trust.store_of(&mailbox, now_ms) {
                Some(store) => Ok(Sender::Store(store)),
                None => Err((StatusCode::UNAUTHORIZED, "store not introduced")),
            },
        }
    }

    fn open_wake(
        &self,
        mailbox: IrohEndpointId,
        wake: &PushWake,
    ) -> Result<hub_core::push::PushRegistrationPlain, PushWakeResult> {
        #[cfg(test)]
        self.opened
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = self
            .keys
            .iter()
            .find(|key| key.key_id() == wake.registration.gateway_key_id)
            .ok_or(PushWakeResult::GONE)?;
        open_push_registration(key, mailbox, &wake.registration)
            .map_err(|_| PushWakeResult::REJECTED)
    }

    /// Pushes one opened registration within its token's rate. A token still
    /// within its spacing or hourly budget answers `RETRY`: the mailbox keeps
    /// the wake and tries again (backing off), so a wake is coalesced, never lost.
    /// The flag tells whether the wake was coalesced, so no provider request was made
    /// and its charge goes back to the store's budget (MBX-08).
    async fn wake(
        &self,
        mailbox: IrohEndpointId,
        registration: hub_core::push::PushRegistrationPlain,
        class: PushWakeClass,
    ) -> (PushWakeResult, bool) {
        let class = match class {
            PushWakeClass::NONE => return (PushWakeResult::SENT, false),
            PushWakeClass::CALL => PushWakeClass::CALL,
            _ => PushWakeClass::MESSAGE,
        };
        // The token the provider really sends to is the one the rate counts.
        let target = push_target(&registration, class);
        let class = target.class;
        let token_key = target.rate_key();
        self.stats.wake(target.platform, class, target.token);
        let (rates, mailbox_rates) = if class == PushWakeClass::CALL {
            (&self.call_rates, &self.mailbox_call_rates)
        } else {
            (&self.message_rates, &self.mailbox_message_rates)
        };
        let mailbox_key = *blake3::Hasher::new()
            .update(mailbox.as_bytes())
            .update(&token_key)
            .finalize()
            .as_bytes();
        let admitted = {
            let now = Instant::now();
            let mut limits = self.limits();
            // The token's own budget is checked first, uncharged, so a wake the token's
            // spacing coalesces spends nothing of this mailbox's share.
            limits.tokens.wait_existing(token_key, 1.0, now).is_zero()
                && limits
                    .mailbox_tokens
                    .take(mailbox_key, mailbox_rates, 1.0, now)
                    .is_ok()
                && limits.tokens.take(token_key, rates, 1.0, now).is_ok()
        };
        if !admitted {
            self.stats.coalesced();
            return (PushWakeResult::RETRY, true);
        }
        let result = self.pusher.push(&registration, class).await;
        self.stats.provider_result(result);
        (result, false)
    }

    /// Local aggregate stats, safe to expose only on a loopback listener.
    pub fn stats(&self) -> Arc<crate::stats::PushStats> {
        Arc::clone(&self.stats)
    }
}

pub fn router(gateway: Arc<Gateway>) -> Router {
    Router::new()
        .route("/v1/wake", post(wake))
        .route("/v1/introduce", post(introduce))
        .route("/health", get(|| async { "ok\n" }))
        .layer(DefaultBodyLimit::max(
            MAX_PUSH_WAKE_BATCH_BODY_BYTES + 1_024,
        ))
        .with_state(gateway)
}

fn refuse(status: StatusCode, reason: &'static str) -> Response {
    eprintln!(
        "push: request refused status={} reason={reason}",
        status.as_u16()
    );
    (status, reason).into_response()
}

/// `429` asking the mailbox to come back after `wait`.
fn retry_after(wait: Duration, reason: &'static str) -> Response {
    eprintln!(
        "push: wake batch deferred reason={reason} wait_ms={}",
        wait.as_millis()
    );
    let seconds = wait.as_secs().saturating_add(1).to_string();
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, seconds)],
        reason,
    )
        .into_response()
}

/// Takes a store's introduction: its signed description in an envelope its
/// endpoint signed. The endpoint may then send wakes until the description
/// expires. Nothing is charged: checking it costs three signature checks.
async fn introduce(State(gateway): State<Arc<Gateway>>, body: Bytes) -> Response {
    take_introduction(&gateway, &body)
}

fn take_introduction(gateway: &Gateway, body: &[u8]) -> Response {
    let now_ms = now_ms();
    let introduced = trust::verify_introduction(body, now_ms).and_then(|introduced| {
        if matches!(gateway.pins.get(&introduced.endpoint), Some(Pin::Blocked)) {
            return Ok(None);
        }
        gateway
            .limits()
            .trust
            .introduce(introduced, now_ms)
            .map(|()| Some(introduced))
    });
    match introduced {
        Ok(Some(_)) => StatusCode::NO_CONTENT.into_response(),
        Ok(None) => refuse(StatusCode::FORBIDDEN, "mailbox blocked"),
        Err(IntroduceError::Conflict) => refuse(
            StatusCode::CONFLICT,
            "endpoint introduced for another store",
        ),
        Err(IntroduceError::Malformed) => {
            refuse(StatusCode::BAD_REQUEST, "not a service description")
        }
        Err(IntroduceError::Forged) => refuse(StatusCode::FORBIDDEN, "bad signature"),
        Err(IntroduceError::Stale) => refuse(StatusCode::BAD_REQUEST, "stale description"),
        Err(IntroduceError::NoPush) => refuse(StatusCode::FORBIDDEN, "push not offered"),
    }
}

fn replay_refusal(replay: Replay) -> Option<Response> {
    match replay {
        Replay::Fresh => None,
        Replay::Replayed => Some(refuse(StatusCode::CONFLICT, "replayed batch")),
        Replay::Stale => Some(refuse(StatusCode::BAD_REQUEST, "stale batch")),
    }
}

/// The refusal the final check would give a batch now, from what is already
/// known, without charging a budget or remembering the nonce.
fn precheck(
    gateway: &Gateway,
    mailbox: IrohEndpointId,
    sender: Sender,
    trusted: bool,
    nonce: [u8; 16],
    issued_at_ms: u64,
    wake_count: usize,
) -> Option<Response> {
    let now = Instant::now();
    let mut limits = gateway.limits();
    if let Some(refused) = replay_refusal(limits.replay.check(mailbox, nonce, issued_at_ms, now)) {
        return Some(refused);
    }
    let cost = wake_count as f64;
    let wait = match sender {
        Sender::Pinned(_) => limits.pinned.wait_existing(mailbox, cost, now),
        Sender::Store(store) => limits.trust.wait(&store, cost, now),
    };
    if !wait.is_zero() {
        return Some(retry_after(wait, "mailbox rate"));
    }
    let ingress = if trusted {
        Duration::ZERO
    } else {
        limits.newcomer_ingress.wait_existing((), cost, now)
    };
    (!ingress.is_zero()).then(|| retry_after(ingress, "gateway busy"))
}

async fn wake(State(gateway): State<Arc<Gateway>>, body: Bytes) -> Response {
    let Ok(signed) = decode_canonical_body::<SignedPushWakeBatch>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "not a signed wake batch");
    };
    let Ok(batch) = verify_push_wake_batch(&signed) else {
        return refuse(StatusCode::FORBIDDEN, "bad signature");
    };
    let now_ms = now_ms();
    if batch.issued_at_ms.abs_diff(now_ms) > MAX_CLOCK_SKEW_MS {
        return refuse(StatusCode::BAD_REQUEST, "stale batch");
    }
    let mailbox = batch.mailbox_endpoint_id;
    // A blocked or unintroduced endpoint is refused before any registration
    // is opened or any budget is touched.
    let sender = match gateway.sender(mailbox, now_ms) {
        Ok(sender) => sender,
        Err((status, reason)) => return refuse(status, reason),
    };
    let tier = match sender {
        Sender::Pinned(_) => Tier::Pinned,
        Sender::Store(store) if gateway.limits().trust.is_proven(&store) => Tier::Proven,
        Sender::Store(_) => Tier::New,
    };
    let trusted = tier != Tier::New;
    let wakes = batch.wakes.into_inner();
    let wake_count = wakes.len();
    // Reserve every wake before creating tasks. The guards move into the
    // tasks, so cancelling a request cannot free capacity before work stops.
    let deadline = Instant::now() + WAKE_DEADLINE;
    let Some(permits) = gateway.admission.reserve(mailbox, tier, wakes.len()) else {
        return retry_after(Duration::from_secs(1), "gateway busy");
    };
    // L13: a replayed batch, or one its store has no budget for now, is
    // refused before any registration is opened. Nothing is charged or
    // remembered here; that waits for the final check below.
    if let Some(refused) = precheck(
        &gateway,
        mailbox,
        sender,
        trusted,
        batch.nonce,
        batch.issued_at_ms,
        wake_count,
    ) {
        return refused;
    }
    let mut prepared = Vec::with_capacity(wakes.len());
    for (wake, mut permit) in wakes.into_iter().zip(permits) {
        let registration = gateway.open_wake(mailbox, &wake);
        if let Ok(registration) = &registration
            && !permit.provider(registration.platform)
        {
            return retry_after(Duration::from_secs(1), "gateway busy");
        }
        prepared.push((registration, wake.class, permit));
    }
    // One lock: a replay refuses first, then a store already past its budget
    // (without charging the newcomers' ingress), then the ingress, then the
    // budget is charged. Only an admitted batch is remembered, so a refused
    // one uses no replay room.
    {
        let now = Instant::now();
        let mut limits = gateway.limits();
        if let Some(refused) = replay_refusal(limits.replay.check(
            mailbox,
            batch.nonce,
            batch.issued_at_ms,
            now,
        )) {
            return refused;
        }
        let cost = wake_count as f64;
        if let Sender::Store(store) = sender {
            let wait = limits.trust.wait(&store, cost, now);
            if !wait.is_zero() {
                return retry_after(wait, "mailbox rate");
            }
            if !trusted
                && let Err(wait) = limits
                    .newcomer_ingress
                    .take((), &[NEWCOMER_INGRESS], cost, now)
            {
                return retry_after(wait, "gateway busy");
            }
        }
        let taken = match sender {
            Sender::Pinned(rates) => limits.pinned.take(mailbox, &rates, cost, now),
            Sender::Store(store) => limits.trust.take(mailbox, store, cost, now),
        };
        if let Err(wait) = taken {
            return retry_after(wait, "mailbox rate");
        }
        limits
            .replay
            .record(mailbox, batch.nonce, batch.issued_at_ms, trusted, now);
    }
    let mut results = vec![PushWakeResult::RETRY; prepared.len()];
    // Whether each result tells of the store: a registration that did not
    // open, or a provider's answer. A gateway key the store cannot know about
    // yet, a token's spacing and a timeout do not.
    let mut counted = vec![false; prepared.len()];
    // Wakes that met their token's spacing: charged, but no provider request was made.
    let mut coalesced = 0_u32;
    let mut tasks = tokio::task::JoinSet::new();
    for (index, (registration, class, permit)) in prepared.into_iter().enumerate() {
        let gateway = Arc::clone(&gateway);
        tasks.spawn(async move {
            let _permit = permit;
            match registration {
                Ok(registration) => {
                    let (result, coalesced) = tokio::time::timeout_at(
                        deadline,
                        gateway.wake(mailbox, registration, class),
                    )
                    .await
                    .unwrap_or((PushWakeResult::RETRY, false));
                    // NONE is answered without a provider send and proves nothing
                    // about this store's tokens or standing.
                    (
                        index,
                        result,
                        result != PushWakeResult::RETRY && class != PushWakeClass::NONE,
                        coalesced,
                    )
                }
                Err(result) => (index, result, result == PushWakeResult::REJECTED, false),
            }
        });
    }
    while let Some(done) = tasks.join_next().await {
        if let Ok((index, result, counts, merged)) = done {
            results[index] = result;
            counted[index] = counts;
            coalesced += u32::from(merged);
        }
    }
    if coalesced > 0 {
        let cost = f64::from(coalesced);
        let now = Instant::now();
        let mut limits = gateway.limits();
        match sender {
            Sender::Pinned(_) => limits.pinned.refund(mailbox, cost, now),
            Sender::Store(store) => {
                limits.trust.refund(mailbox, store, cost, now);
                if !trusted {
                    limits.newcomer_ingress.refund((), cost, now);
                }
            }
        }
    }
    if let Sender::Store(store) = sender {
        let now = Instant::now();
        let counted_results = results
            .iter()
            .zip(&counted)
            .filter(|(_, counts)| **counts)
            .map(|(result, _)| *result);
        gateway
            .limits()
            .trust
            .record(mailbox, store, counted_results, now);
    }
    // One line per batch: the counts, never a token or a mailbox key (m12).
    let count = |kind: PushWakeResult| results.iter().filter(|result| **result == kind).count();
    eprintln!(
        "push: wake batch sender={} wakes={} sent={} gone={} retry={} rejected={}",
        match sender {
            Sender::Pinned(_) => "pinned",
            Sender::Store(_) if trusted => "proven",
            Sender::Store(_) => "new",
        },
        results.len(),
        count(PushWakeResult::SENT),
        count(PushWakeResult::GONE),
        count(PushWakeResult::RETRY),
        count(PushWakeResult::REJECTED),
    );
    let Ok(results) = BoundedVec::new(results) else {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "results");
    };
    match encode_canonical_body(&PushWakeBatchResponse {
        version: WireVersion::new(),
        results,
        ext: PushWakeBatchResponseExt::default(),
    }) {
        Ok(bytes) => ([(header::CONTENT_TYPE, CONTENT_TYPE)], bytes).into_response(),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "results"),
    }
}

#[cfg(test)]
mod tests {
    mod load_tests;
    mod trust_tests;
    use hub_core::{
        bounded::BoundedBytes,
        push::{
            PushEnvironment, PushPlatform, PushRegistrationPlain, PushRegistrationPlainExt,
            PushWakeBatchBody, PushWakeBatchBodyExt,
        },
        wire::Ed25519Signature,
    };
    use hub_crypto::{
        OsEntropy,
        push::{push_wake_batch_signing_message, seal_push_registration},
    };

    use super::*;
    use crate::providers::PushFuture;

    /// Counts pushes and answers `SENT`.
    #[derive(Default)]
    struct Counting(Mutex<Vec<PushWakeClass>>);

    impl Pusher for Counting {
        fn push<'a>(
            &'a self,
            _registration: &'a PushRegistrationPlain,
            class: PushWakeClass,
        ) -> PushFuture<'a> {
            self.0.lock().unwrap().push(class);
            Box::pin(async { PushWakeResult::SENT })
        }
    }

    struct Fixture {
        gateway: Arc<Gateway>,
        pushed: Arc<Counting>,
        signer: ed25519_dalek::SigningKey,
        key: hub_core::wire::X25519PublicKey,
    }

    /// A gateway with no pins and the fixture's store (marker 5) introduced.
    fn fixture() -> Fixture {
        fixture_with(LimitsSection::default(), &[]).introduced()
    }

    /// A gateway with `limits` that pins the mailboxes of `listed` markers.
    fn fixture_with(limits: LimitsSection, listed: &[u8]) -> Fixture {
        let secret = PushGatewaySecret::generate(&mut OsEntropy).unwrap();
        let key = secret.public_key();
        let pushed = Arc::new(Counting::default());
        let mailboxes: Vec<_> = listed
            .iter()
            .map(|marker| {
                let signer = ed25519_dalek::SigningKey::from_bytes(&[*marker; 32]);
                (
                    IrohEndpointId::from_bytes(signer.verifying_key().to_bytes()),
                    MailboxRate {
                        per_second: 200,
                        burst: 400,
                        block: false,
                    },
                )
            })
            .collect();
        let gateway = Arc::new(Gateway::new(
            vec![secret],
            Arc::clone(&pushed) as Arc<dyn Pusher>,
            limits,
            &mailboxes,
            false,
        ));
        Fixture {
            gateway,
            pushed,
            signer: ed25519_dalek::SigningKey::from_bytes(&[5; 32]),
            key,
        }
    }

    impl Fixture {
        fn mailbox(&self) -> IrohEndpointId {
            IrohEndpointId::from_bytes(self.signer.verifying_key().to_bytes())
        }

        fn wake(&self, token: u8, class: PushWakeClass, sealed_for: IrohEndpointId) -> PushWake {
            let plain = PushRegistrationPlain {
                version: WireVersion::new(),
                platform: PushPlatform::FCM,
                environment: PushEnvironment::PRODUCTION,
                token: BoundedBytes::new(vec![token; 40]).unwrap(),
                voip_token: None,
                created_at_ms: 0,
                ext: PushRegistrationPlainExt::default(),
            };
            PushWake {
                class,
                registration: seal_push_registration(self.key, sealed_for, &plain, &mut OsEntropy)
                    .unwrap(),
            }
        }

        /// An iOS registration: `alert` and `voip` tokens.
        fn apns_wake(&self, alert: u8, voip: u8, class: PushWakeClass) -> PushWake {
            let plain = PushRegistrationPlain {
                version: WireVersion::new(),
                platform: PushPlatform::APNS,
                environment: PushEnvironment::PRODUCTION,
                token: BoundedBytes::new(vec![alert; 32]).unwrap(),
                voip_token: Some(BoundedBytes::new(vec![voip; 32]).unwrap()),
                created_at_ms: 0,
                ext: PushRegistrationPlainExt::default(),
            };
            PushWake {
                class,
                registration: seal_push_registration(
                    self.key,
                    self.mailbox(),
                    &plain,
                    &mut OsEntropy,
                )
                .unwrap(),
            }
        }

        /// This mailbox's store description, signed by its own service key,
        /// offering push when `flags` says so.
        fn description(&self, flags: u32, issued_at: u64) -> Vec<u8> {
            self.description_by(self.signer.to_bytes()[0], self.mailbox(), flags, issued_at)
        }

        /// A description of `endpoint` by service `marker`, any key may sign.
        fn description_by(
            &self,
            marker: u8,
            endpoint: IrohEndpointId,
            flags: u32,
            issued_at: u64,
        ) -> Vec<u8> {
            let service = hub_crypto::mailbox::MailboxSigningKey::from_seed(
                zeroize::Zeroizing::new([marker.wrapping_add(100); 32]),
            );
            let (descriptor, introduction) = service
                .sign_service_description(
                    hub_core::mailbox::service::Descriptor {
                        store_id: hub_core::mailbox::ids::StoreId::from_bytes([marker; 16]),
                        endpoint: endpoint.as_bytes().to_owned(),
                        service_key: service.public_key().into_bytes(),
                        region: BoundedBytes::new(b"eu-1".to_vec()).unwrap(),
                        relays: BoundedVec::new(Vec::new()).unwrap(),
                        issued_at,
                        expires_at: issued_at + hub_crypto::mailbox::DESCRIPTOR_LIFETIME_MS,
                        optional_flags: flags,
                        plan: hub_core::codec::CanonicalBytes::from_value(
                            &hub_core::mailbox::provisioning::Plan::DEFAULT_CERTIFICATE,
                        )
                        .unwrap(),
                        signature: Ed25519Signature::from_bytes([0; 64]),
                        ext: Default::default(),
                    },
                    BoundedBytes::new(Vec::new()).unwrap(),
                )
                .unwrap();
            encode_canonical_body(&hub_core::mailbox::replies::DescribeReply {
                descriptor: hub_core::codec::CanonicalBytes::from_value(&descriptor).unwrap(),
                introduction: hub_core::codec::CanonicalBytes::from_value(&introduction).unwrap(),
                server_time_ms: Some(issued_at),
                certificate: None,
                ext: Default::default(),
            })
            .unwrap()
        }

        /// `description` in an introduction envelope this mailbox's endpoint
        /// key signs, naming `endpoint`.
        fn envelope_for(&self, endpoint: IrohEndpointId, description: &[u8]) -> Vec<u8> {
            let introduction = hub_crypto::push::PushIntroduction {
                endpoint,
                issued_at_ms: now_ms(),
                nonce: [7; 16],
                description,
            };
            let signature = ed25519_dalek::Signer::sign(
                &self.signer,
                &hub_crypto::push::push_introduction_signing_message(
                    endpoint,
                    introduction.issued_at_ms,
                    introduction.nonce,
                    description,
                ),
            );
            hub_crypto::push::encode_push_introduction(
                introduction,
                Ed25519Signature::from_bytes(signature.to_bytes()),
            )
        }

        fn envelope(&self, description: &[u8]) -> Vec<u8> {
            self.envelope_for(self.mailbox(), description)
        }

        /// Introduces this mailbox's store as the mailbox does.
        fn introduce(&self) -> StatusCode {
            let description = self.description(hub_core::mailbox::service::OPTIONAL_PUSH, now_ms());
            take_introduction(&self.gateway, &self.envelope(&description)).status()
        }

        fn introduced(self) -> Self {
            assert_eq!(self.introduce(), StatusCode::NO_CONTENT);
            self
        }

        /// Another mailbox on the same gateway.
        fn other_mailbox(&self, marker: u8) -> Self {
            Self {
                gateway: Arc::clone(&self.gateway),
                pushed: Arc::clone(&self.pushed),
                signer: ed25519_dalek::SigningKey::from_bytes(&[marker; 32]),
                key: self.key,
            }
        }

        fn batch(&self, wakes: Vec<PushWake>, nonce: u8, issued_at_ms: u64) -> Bytes {
            let body = encode_canonical_body(&PushWakeBatchBody {
                version: WireVersion::new(),
                mailbox_endpoint_id: self.mailbox(),
                issued_at_ms,
                nonce: [nonce; 16],
                wakes: BoundedVec::new(wakes).unwrap(),
                ext: PushWakeBatchBodyExt::default(),
            })
            .unwrap();
            let signature =
                ed25519_dalek::Signer::sign(&self.signer, &push_wake_batch_signing_message(&body));
            Bytes::from(
                encode_canonical_body(&SignedPushWakeBatch {
                    version: WireVersion::new(),
                    body: BoundedBytes::new(body).unwrap(),
                    signature: Ed25519Signature::from_bytes(signature.to_bytes()),
                })
                .unwrap(),
            )
        }
    }

    fn now_ms() -> u64 {
        u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
    }

    async fn post(gateway: &Arc<Gateway>, body: Bytes) -> (StatusCode, Vec<PushWakeResult>) {
        let response = wake(State(Arc::clone(gateway)), body).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let results = decode_canonical_body::<PushWakeBatchResponse>(&bytes)
            .map(|response| response.results.into_inner())
            .unwrap_or_default();
        (status, results)
    }

    #[tokio::test]
    async fn a_signed_batch_pushes_each_wake_within_its_rate() {
        let fixture = fixture();
        let other_mailbox = IrohEndpointId::from_bytes([9; 32]);
        let wakes = vec![
            fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox()),
            fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox()),
            fixture.wake(2, PushWakeClass::CALL, fixture.mailbox()),
            fixture.wake(3, PushWakeClass::MESSAGE, other_mailbox),
        ];
        let (status, results) = post(&fixture.gateway, fixture.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        // The two wakes of one token race; one goes, the other meets its
        // spacing and is handed back for a retry, never dropped.
        let mut first_two = results[..2].to_vec();
        first_two.sort();
        assert_eq!(first_two, vec![PushWakeResult::SENT, PushWakeResult::RETRY]);
        assert_eq!(
            results[2..],
            [PushWakeResult::SENT, PushWakeResult::REJECTED]
        );
        assert_eq!(fixture.pushed.0.lock().unwrap().len(), 2);
    }

    /// 0.0.3 review V2: one mailbox holding a device's sealed registration spends at most a
    /// quarter of that device's hourly wakes; another mailbox's wakes to the same device still
    /// go out.
    #[tokio::test]
    async fn one_mailbox_cannot_spend_a_devices_whole_wake_budget() {
        let fixture = fixture_with(
            LimitsSection {
                message_spacing_ms: 1,
                messages_per_hour: 8,
                ..LimitsSection::default()
            },
            &[],
        );
        let plain = |token: u8| PushRegistrationPlain {
            version: WireVersion::new(),
            platform: PushPlatform::FCM,
            environment: PushEnvironment::PRODUCTION,
            token: BoundedBytes::new(vec![token; 40]).unwrap(),
            voip_token: None,
            created_at_ms: 0,
            ext: PushRegistrationPlainExt::default(),
        };
        let hostile = IrohEndpointId::from_bytes([31; 32]);
        let honest = IrohEndpointId::from_bytes([32; 32]);
        let mut sent = 0;
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(3)).await;
            let (result, _) = fixture
                .gateway
                .wake(hostile, plain(1), PushWakeClass::MESSAGE)
                .await;
            sent += usize::from(result == PushWakeResult::SENT);
        }
        assert_eq!(sent, 2, "a quarter of eight");
        tokio::time::sleep(Duration::from_millis(3)).await;
        let (result, _) = fixture
            .gateway
            .wake(honest, plain(1), PushWakeClass::MESSAGE)
            .await;
        assert_eq!(
            result,
            PushWakeResult::SENT,
            "the honest mailbox still wakes the device"
        );
    }

    /// MBX-08: a wake that meets its token's spacing makes no provider request, so it is
    /// given back to the store's budget; slots sharing one token no longer spend it.
    #[tokio::test]
    async fn coalesced_wakes_are_given_back_to_the_stores_budget() {
        let fixture = fixture();
        let wakes = (0..64)
            .map(|_| fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox()))
            .collect();
        let (status, results) = post(&fixture.gateway, fixture.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            results
                .iter()
                .filter(|result| **result == PushWakeResult::SENT)
                .count(),
            1
        );
        let wakes = (2..65)
            .map(|token| fixture.wake(token, PushWakeClass::MESSAGE, fixture.mailbox()))
            .collect();
        let (status, results) = post(&fixture.gateway, fixture.batch(wakes, 2, now_ms())).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the coalesced wakes spent the budget"
        );
        assert_eq!(results, vec![PushWakeResult::SENT; 63]);
    }

    #[tokio::test]
    async fn a_new_store_can_send_one_full_64_wake_batch() {
        let fixture = fixture();
        let wakes = (0..64)
            .map(|token| fixture.wake(token, PushWakeClass::MESSAGE, fixture.mailbox()))
            .collect();
        let (status, results) = post(&fixture.gateway, fixture.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT; 64]);
        assert_eq!(fixture.pushed.0.lock().unwrap().len(), 64);
        // The documented provider bucket is 120 messages/hour with a full
        // 120-token burst, so one 64-wake batch is never blocked; 1,200 was
        // the old 10x default and contradicted the security doc.
        let defaults = LimitsSection::default();
        assert_eq!(defaults.message_spacing_ms, 3_000);
        assert_eq!(defaults.messages_per_hour, 120);
        assert_eq!(defaults.call_spacing_ms, 2_000);
        assert_eq!(defaults.calls_per_hour, 30);
    }

    #[tokio::test]
    async fn bad_stale_and_replayed_batches_are_refused() {
        let fixture = fixture();
        let wake = || vec![fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox())];
        let mut forged = fixture.batch(wake(), 1, now_ms()).to_vec();
        let last = forged.len() - 1;
        forged[last] ^= 1;
        assert_eq!(
            post(&fixture.gateway, Bytes::from(forged)).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post(
                &fixture.gateway,
                fixture.batch(wake(), 2, now_ms() - 120_000)
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
        let batch = fixture.batch(wake(), 3, now_ms());
        assert_eq!(
            post(&fixture.gateway, batch.clone()).await.0,
            StatusCode::OK
        );
        assert_eq!(post(&fixture.gateway, batch).await.0, StatusCode::CONFLICT);
        assert!(fixture.pushed.0.lock().unwrap().len() <= 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_store_meets_its_rate() {
        let fixture = fixture();
        let mut refused = false;
        for nonce in 0..=64_u8 {
            let wakes = vec![fixture.wake(nonce, PushWakeClass::MESSAGE, fixture.mailbox())];
            let (status, _) = post(&fixture.gateway, fixture.batch(wakes, nonce, now_ms())).await;
            refused |= status == StatusCode::TOO_MANY_REQUESTS;
        }
        assert!(refused, "past its burst a mailbox is asked to wait");
    }

    /// review F2: batches refused past their mailbox's rate leave no nonce in
    /// the replay window, and another mailbox is served all the while.
    #[tokio::test]
    async fn refused_batches_use_no_replay_room_and_others_go_on() {
        let fixture = fixture();
        let burst = 64;
        let mut refused = 0;
        for nonce in 0..100_u8 {
            let wakes = vec![fixture.wake(nonce, PushWakeClass::MESSAGE, fixture.mailbox())];
            let (status, _) = post(&fixture.gateway, fixture.batch(wakes, nonce, now_ms())).await;
            if status == StatusCode::TOO_MANY_REQUESTS {
                refused += 1;
            }
        }
        assert!(refused >= 100 - burst - 1);
        assert!(
            fixture.gateway.limits().replay.len() <= burst + 1,
            "only admitted batches are remembered"
        );
        let other = fixture.other_mailbox(6).introduced();
        let wakes = vec![other.wake(200, PushWakeClass::MESSAGE, other.mailbox())];
        let (status, results) = post(&other.gateway, other.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT]);
    }

    /// review F3: a call's rate counts the VoIP token it goes to, so the same
    /// VoIP token under another alert token is still one recipient.
    #[tokio::test]
    async fn a_call_rate_counts_the_voip_token_it_goes_to() {
        let fixture = fixture();
        let first = vec![fixture.apns_wake(1, 9, PushWakeClass::CALL)];
        let (_, results) = post(&fixture.gateway, fixture.batch(first, 1, now_ms())).await;
        assert_eq!(results, vec![PushWakeResult::SENT]);
        let same_voip = vec![fixture.apns_wake(2, 9, PushWakeClass::CALL)];
        let (_, results) = post(&fixture.gateway, fixture.batch(same_voip, 2, now_ms())).await;
        assert_eq!(results, vec![PushWakeResult::RETRY]);
        let other_voip = vec![fixture.apns_wake(2, 8, PushWakeClass::CALL)];
        let (_, results) = post(&fixture.gateway, fixture.batch(other_voip, 3, now_ms())).await;
        assert_eq!(results, vec![PushWakeResult::SENT]);
        assert_eq!(
            fixture.pushed.0.lock().unwrap().as_slice(),
            [PushWakeClass::CALL, PushWakeClass::CALL]
        );
    }

    /// L13: a replayed batch, or one past its mailbox's rate, opens no
    /// registration at all.
    #[tokio::test(start_paused = true)]
    async fn refused_batches_open_no_registration() {
        let fixture = fixture();
        let opened = || {
            fixture
                .gateway
                .opened
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let full = |nonce: u8| {
            fixture.batch(
                (0..64)
                    .map(|token| fixture.wake(token, PushWakeClass::MESSAGE, fixture.mailbox()))
                    .collect(),
                nonce,
                now_ms(),
            )
        };
        let first = full(1);
        assert_eq!(
            post(&fixture.gateway, first.clone()).await.0,
            StatusCode::OK
        );
        assert_eq!(opened(), 64);
        assert_eq!(post(&fixture.gateway, first).await.0, StatusCode::CONFLICT);
        // The mailbox spent its burst of 64 on the first batch.
        assert_eq!(
            post(&fixture.gateway, full(2)).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(opened(), 64, "no refused batch opened a registration");
    }

    /// M-04: new stores hold one full batch in flight between them; pinned and
    /// proven stores keep the rest of the global and provider pools.
    #[test]
    fn new_stores_never_take_the_trusted_reserve() {
        let admission = Arc::new(Admission::default());
        let source = |marker: u8| IrohEndpointId::from_bytes([marker; 32]);
        let mut unlisted = admission.reserve(source(1), Tier::New, 64).unwrap();
        for permit in &mut unlisted {
            assert!(permit.provider(PushPlatform::FCM));
        }
        assert!(
            admission.reserve(source(2), Tier::New, 1).is_none(),
            "another fresh key finds the unlisted share spent"
        );
        let mut listed = Vec::new();
        for marker in 3..6 {
            listed.extend(admission.reserve(source(marker), Tier::Proven, 64).unwrap());
        }
        assert_eq!(admission.used(), 256);
        let fcm = listed
            .iter_mut()
            .map(|permit| permit.provider(PushPlatform::FCM))
            .filter(|admitted| *admitted)
            .count();
        assert_eq!(fcm, 64, "the FCM pool keeps 128 - 64 for listed mailboxes");
        drop(unlisted);
        assert!(admission.reserve(source(2), Tier::New, 64).is_some());
    }

    /// SRV-12: proven stores that fill every shared permit and the shared
    /// provider pool still leave a full batch for a pinned mailbox.
    #[test]
    fn proven_stores_never_take_the_pinned_reserve() {
        let admission = Arc::new(Admission::default());
        let source = |marker: u8| IrohEndpointId::from_bytes([marker; 32]);
        let mut proven = Vec::new();
        for marker in 1..=4 {
            proven.extend(admission.reserve(source(marker), Tier::Proven, 64).unwrap());
        }
        assert_eq!(
            proven
                .iter_mut()
                .map(|permit| permit.provider(PushPlatform::FCM))
                .filter(|admitted| *admitted)
                .count(),
            128
        );
        assert!(
            admission.reserve(source(5), Tier::Proven, 1).is_none(),
            "the shared permits are spent"
        );
        let mut pinned = admission
            .reserve(source(9), Tier::Pinned, 64)
            .expect("a pinned mailbox keeps a full batch");
        assert!(
            pinned
                .iter_mut()
                .all(|permit| permit.provider(PushPlatform::FCM)),
            "and its provider calls"
        );
        drop(proven);
        drop(pinned);
        assert_eq!(admission.used(), 0);
    }
}
