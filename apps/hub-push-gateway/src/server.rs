//! `POST /v1/wake`: checks a mailbox's signed batch (signature, freshness,
//! the allowlist, replay, the mailbox's rate), then opens each registration with the
//! gateway key it names, bound to that mailbox, and pushes it within the
//! device's rate. `GET /health` answers `ok`.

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
use admission::Admission;
const WAKE_DEADLINE: Duration = Duration::from_secs(10);

use crate::{
    config::{LimitsSection, MailboxRate},
    limits::{Limiter, Rate, Replay, ReplayWindow},
    providers::{Pusher, push_target},
};

/// How far a batch's issue time may be from the gateway's clock.
const MAX_CLOCK_SKEW_MS: u64 = 60_000;
const REPLAY_WINDOW: Duration = Duration::from_secs(120);
const REPLAY_CAPACITY: usize = 200_000;
/// One mailbox's share of the replay window: well above what the fastest
/// allowlisted rate sends in a window, far below the whole (review F2).
const REPLAY_PER_MAILBOX: usize = 25_000;
/// Wakes all mailboxes outside the allowlist may send together, a second
/// and in a burst, when `[limits] unknown_mailboxes` lets them in at all:
/// fresh endpoint keys each get their own rate, so this bounds them together
/// to a small provider budget, and keeps what they can put in the replay
/// window well under its capacity (120 s at 50/s is 6,000). Allowlisted
/// mailboxes are outside it.
const UNKNOWN_INGRESS: Rate = Rate {
    per_second: 50.0,
    burst: 128.0,
};
const MAILBOX_CAPACITY: usize = 100_000;
const TOKEN_CAPACITY: usize = 1_000_000;
const CONTENT_TYPE: &str = "application/x-hub-postcard";

pub struct Gateway {
    keys: Vec<PushGatewaySecret>,
    pusher: Arc<dyn Pusher>,
    mailbox_rates: HashMap<IrohEndpointId, [Rate; 1]>,
    /// Whether mailboxes outside `mailbox_rates` are served at all.
    unknown_mailboxes: bool,
    unknown_mailbox_rates: [Rate; 2],
    message_rates: [Rate; 2],
    call_rates: [Rate; 2],
    state: Mutex<Limits>,
    admission: Arc<Admission>,
    /// Registrations opened so far, for the tests that count HPKE work.
    #[cfg(test)]
    opened: std::sync::atomic::AtomicUsize,
}

struct Limits {
    replay: ReplayWindow<IrohEndpointId>,
    /// Allowlisted mailboxes, one bucket each: never full, so no stream of
    /// new keys can crowd the operator's own mailboxes out of their rate.
    allowlisted: Limiter<IrohEndpointId>,
    mailboxes: Limiter<IrohEndpointId>,
    unknown_ingress: Limiter<()>,
    tokens: Limiter<[u8; 32]>,
}

impl Gateway {
    pub fn new(
        keys: Vec<PushGatewaySecret>,
        pusher: Arc<dyn Pusher>,
        limits: LimitsSection,
        mailboxes: &[(IrohEndpointId, MailboxRate)],
    ) -> Self {
        Self {
            keys,
            pusher,
            admission: Arc::new(Admission::default()),
            #[cfg(test)]
            opened: std::sync::atomic::AtomicUsize::new(0),
            mailbox_rates: mailboxes
                .iter()
                .map(|(id, rate)| {
                    (
                        *id,
                        [Rate {
                            per_second: f64::from(rate.per_second),
                            burst: f64::from(rate.burst),
                        }],
                    )
                })
                .collect(),
            unknown_mailboxes: limits.unknown_mailboxes,
            unknown_mailbox_rates: [
                Rate {
                    per_second: f64::from(limits.unknown_mailbox_per_second),
                    burst: f64::from(limits.unknown_mailbox_burst),
                },
                Rate::per(limits.unknown_mailbox_per_day, Duration::from_secs(86_400)),
            ],
            message_rates: [
                Rate::spaced(Duration::from_millis(limits.message_spacing_ms)),
                Rate::per(limits.messages_per_hour, Duration::from_secs(3_600)),
            ],
            call_rates: [
                Rate::spaced(Duration::from_millis(limits.call_spacing_ms)),
                Rate::per(limits.calls_per_hour, Duration::from_secs(3_600)),
            ],
            state: Mutex::new(Limits {
                replay: ReplayWindow::new(REPLAY_WINDOW, REPLAY_CAPACITY, REPLAY_PER_MAILBOX),
                allowlisted: Limiter::new(mailboxes.len().max(1)),
                mailboxes: Limiter::new(MAILBOX_CAPACITY),
                unknown_ingress: Limiter::new(1),
                tokens: Limiter::new(TOKEN_CAPACITY),
            }),
        }
    }

    #[cfg(feature = "swarm-hooks")]
    #[allow(
        dead_code,
        reason = "used by the swarm library surface, not the gateway binary"
    )]
    pub fn swarm_mailbox_capacity(&mut self, capacity: usize) {
        self.limits().mailboxes = Limiter::new(capacity);
    }

    fn limits(&self) -> std::sync::MutexGuard<'_, Limits> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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

    async fn wake(
        &self,
        registration: hub_core::push::PushRegistrationPlain,
        class: PushWakeClass,
    ) -> PushWakeResult {
        let class = match class {
            PushWakeClass::NONE => return PushWakeResult::SENT,
            PushWakeClass::CALL => PushWakeClass::CALL,
            _ => PushWakeClass::MESSAGE,
        };
        // The token the provider really sends to is the one the rate counts.
        let target = push_target(&registration, class);
        let class = target.class;
        let token_key = target.rate_key();
        let rates = if class == PushWakeClass::CALL {
            &self.call_rates
        } else {
            &self.message_rates
        };
        if self
            .limits()
            .tokens
            .take(token_key, rates, 1.0, Instant::now())
            .is_err()
        {
            return PushWakeResult::RATE_LIMITED;
        }
        self.pusher.push(&registration, class).await
    }
}

pub fn router(gateway: Arc<Gateway>) -> Router {
    Router::new()
        .route("/v1/wake", post(wake))
        .route("/health", get(|| async { "ok\n" }))
        .layer(DefaultBodyLimit::max(
            MAX_PUSH_WAKE_BATCH_BODY_BYTES + 1_024,
        ))
        .with_state(gateway)
}

fn refuse(status: StatusCode, reason: &'static str) -> Response {
    eprintln!(
        "push: wake batch refused status={} reason={reason}",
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

/// The refusal the final check would give a batch now, from what is already
/// known, without charging a rate or remembering the nonce.
fn precheck(
    gateway: &Gateway,
    mailbox: IrohEndpointId,
    known: Option<&[Rate; 1]>,
    nonce: [u8; 16],
    wake_count: usize,
) -> Option<Response> {
    let now = Instant::now();
    let mut limits = gateway.limits();
    match limits.replay.check(mailbox, nonce, now) {
        Replay::Fresh => {}
        Replay::Replayed => return Some(refuse(StatusCode::CONFLICT, "replayed batch")),
        Replay::Full => {
            return Some(retry_after(Duration::from_secs(10), "replay window full"));
        }
    }
    let cost = wake_count as f64;
    let mailbox_wait = match known {
        Some(rates) => limits.allowlisted.wait_existing(mailbox, rates, cost, now),
        None => limits
            .mailboxes
            .wait_existing(mailbox, &gateway.unknown_mailbox_rates, cost, now),
    };
    if !mailbox_wait.is_zero() {
        return Some(retry_after(mailbox_wait, "mailbox rate"));
    }
    let ingress_wait = if known.is_none() {
        limits
            .unknown_ingress
            .wait_existing((), &[UNKNOWN_INGRESS], cost, now)
    } else {
        Duration::ZERO
    };
    (!ingress_wait.is_zero()).then(|| retry_after(ingress_wait, "gateway busy"))
}

async fn wake(State(gateway): State<Arc<Gateway>>, body: Bytes) -> Response {
    let Ok(signed) = decode_canonical_body::<SignedPushWakeBatch>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "not a signed wake batch");
    };
    let Ok(batch) = verify_push_wake_batch(&signed) else {
        return refuse(StatusCode::FORBIDDEN, "bad signature");
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX));
    if batch.issued_at_ms.abs_diff(now_ms) > MAX_CLOCK_SKEW_MS {
        return refuse(StatusCode::BAD_REQUEST, "stale batch");
    }
    let mailbox = batch.mailbox_endpoint_id;
    let known = gateway.mailbox_rates.get(&mailbox);
    // A mailbox outside the allowlist gets no provider budget unless the
    // operator opened one; refused before any registration is opened.
    if known.is_none() && !gateway.unknown_mailboxes {
        return refuse(StatusCode::FORBIDDEN, "mailbox not listed");
    }
    let wakes = batch.wakes.into_inner();
    let wake_count = wakes.len();
    // Reserve every wake before creating tasks. The guards move into the
    // tasks, so cancelling a request cannot free capacity before work stops.
    let deadline = Instant::now() + WAKE_DEADLINE;
    let Some(permits) = gateway
        .admission
        .reserve(mailbox, known.is_some(), wakes.len())
    else {
        return retry_after(Duration::from_secs(1), "gateway busy");
    };
    // L13: a replayed batch, or one its mailbox or the shared ingress has no
    // room for now, is refused before any registration is opened. Nothing is
    // charged or remembered here; that waits for the final check below.
    if let Some(refused) = precheck(&gateway, mailbox, known, batch.nonce, wake_count) {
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
    // One lock, in this order (review F2): a replay or a full window refuses
    // first; refuse an already limited mailbox without charging shared ingress.
    // New buckets/cleanup still follow ingress admission. Only admitted batches
    // are remembered, so
    // a refused one uses no room in the replay window.
    {
        let now = Instant::now();
        let mut limits = gateway.limits();
        match limits.replay.check(mailbox, batch.nonce, now) {
            Replay::Fresh => {}
            Replay::Replayed => return refuse(StatusCode::CONFLICT, "replayed batch"),
            Replay::Full => return retry_after(Duration::from_secs(10), "replay window full"),
        }
        if known.is_none() {
            let wait = limits.mailboxes.wait_existing(
                mailbox,
                &gateway.unknown_mailbox_rates,
                wake_count as f64,
                now,
            );
            if !wait.is_zero() {
                return retry_after(wait, "mailbox rate");
            }
        }
        if known.is_none()
            && let Err(wait) =
                limits
                    .unknown_ingress
                    .take((), &[UNKNOWN_INGRESS], wake_count as f64, now)
        {
            return retry_after(wait, "gateway busy");
        }
        let taken = match known {
            Some(rates) => limits
                .allowlisted
                .take(mailbox, rates, wake_count as f64, now),
            None => limits.mailboxes.take(
                mailbox,
                &gateway.unknown_mailbox_rates,
                wake_count as f64,
                now,
            ),
        };
        if let Err(wait) = taken {
            return retry_after(wait, "mailbox rate");
        }
        limits.replay.record(mailbox, batch.nonce, now);
    }
    let mut results = vec![PushWakeResult::RETRY; prepared.len()];
    let mut tasks = tokio::task::JoinSet::new();
    for (index, (registration, class, permit)) in prepared.into_iter().enumerate() {
        let gateway = Arc::clone(&gateway);
        tasks.spawn(async move {
            let _permit = permit;
            let result = match registration {
                Ok(registration) => {
                    tokio::time::timeout_at(deadline, gateway.wake(registration, class))
                        .await
                        .unwrap_or(PushWakeResult::RETRY)
                }
                Err(result) => result,
            };
            (index, result)
        });
    }
    while let Some(done) = tasks.join_next().await {
        if let Ok((index, result)) = done {
            results[index] = result;
        }
    }
    // One line per batch: the counts, never a token or a mailbox key (m12).
    let count = |kind: PushWakeResult| results.iter().filter(|result| **result == kind).count();
    eprintln!(
        "push: wake batch listed_mailbox={} wakes={} sent={} gone={} rate_limited={} retry={} rejected={}",
        known.is_some(),
        results.len(),
        count(PushWakeResult::SENT),
        count(PushWakeResult::GONE),
        count(PushWakeResult::RATE_LIMITED),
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

    /// A gateway serving unlisted mailboxes, the fixture's (marker 5) among them.
    fn fixture() -> Fixture {
        fixture_with(
            LimitsSection {
                unknown_mailboxes: true,
                ..LimitsSection::default()
            },
            &[],
        )
    }

    /// A gateway with `limits` that allowlists the mailboxes of `listed` markers.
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
                    },
                )
            })
            .collect();
        let gateway = Arc::new(Gateway::new(
            vec![secret],
            Arc::clone(&pushed) as Arc<dyn Pusher>,
            limits,
            &mailboxes,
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
        // The two wakes of one token race; one goes, the other meets its spacing.
        let mut first_two = results[..2].to_vec();
        first_two.sort();
        assert_eq!(
            first_two,
            vec![PushWakeResult::SENT, PushWakeResult::RATE_LIMITED]
        );
        assert_eq!(
            results[2..],
            [PushWakeResult::SENT, PushWakeResult::REJECTED]
        );
        assert_eq!(fixture.pushed.0.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn an_unknown_home_mailbox_can_send_one_full_64_wake_batch() {
        let fixture = fixture();
        let wakes = (0..64)
            .map(|token| fixture.wake(token, PushWakeClass::MESSAGE, fixture.mailbox()))
            .collect();
        let (status, results) = post(&fixture.gateway, fixture.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT; 64]);
        assert_eq!(fixture.pushed.0.lock().unwrap().len(), 64);
        let defaults = LimitsSection::default();
        assert_eq!(defaults.unknown_mailbox_per_day, 5_000);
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

    #[tokio::test]
    async fn an_unknown_mailbox_meets_its_rate() {
        let fixture = fixture();
        let limits = LimitsSection::default();
        let mut refused = false;
        for nonce in 0..=limits.unknown_mailbox_burst as u8 {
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
        let burst = LimitsSection::default().unknown_mailbox_burst as usize;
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
        let other = fixture.other_mailbox(6);
        let wakes = vec![other.wake(200, PushWakeClass::MESSAGE, other.mailbox())];
        let (status, results) = post(&other.gateway, other.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT]);
    }

    /// An allowlisted mailbox keeps its own bucket while the shared table of
    /// unknown mailboxes is full and refusing new keys.
    #[tokio::test]
    async fn a_full_unknown_table_never_refuses_an_allowlisted_mailbox() {
        let secret = PushGatewaySecret::generate(&mut OsEntropy).unwrap();
        let key = secret.public_key();
        let pushed = Arc::new(Counting::default());
        let signer = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let ours = IrohEndpointId::from_bytes(signer.verifying_key().to_bytes());
        let rate = MailboxRate {
            per_second: 200,
            burst: 400,
        };
        let gateway = Arc::new(Gateway::new(
            vec![secret],
            Arc::clone(&pushed) as Arc<dyn Pusher>,
            LimitsSection {
                unknown_mailboxes: true,
                ..LimitsSection::default()
            },
            &[(ours, rate)],
        ));
        let fixture = Fixture {
            gateway: Arc::clone(&gateway),
            pushed,
            signer,
            key,
        };
        {
            let mut limits = gateway.limits();
            let now = Instant::now();
            for index in 0..MAILBOX_CAPACITY as u32 {
                let mut id = [0; 32];
                id[..4].copy_from_slice(&index.to_le_bytes());
                limits
                    .mailboxes
                    .take(
                        IrohEndpointId::from_bytes(id),
                        &gateway.unknown_mailbox_rates,
                        LimitsSection::default().unknown_mailbox_burst as f64,
                        now,
                    )
                    .unwrap();
            }
        }
        let stranger = fixture.other_mailbox(8);
        let wakes = vec![stranger.wake(9, PushWakeClass::MESSAGE, stranger.mailbox())];
        let (status, _) = post(&gateway, stranger.batch(wakes, 1, now_ms())).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the shared table is full"
        );
        let wakes = vec![fixture.wake(10, PushWakeClass::MESSAGE, fixture.mailbox())];
        let (status, results) = post(&gateway, fixture.batch(wakes, 2, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_limited_existing_mailbox_cannot_drain_shared_ingress() {
        let fixture = fixture();
        fixture
            .gateway
            .limits()
            .mailboxes
            .take(
                fixture.mailbox(),
                &fixture.gateway.unknown_mailbox_rates,
                LimitsSection::default().unknown_mailbox_burst as f64,
                Instant::now(),
            )
            .unwrap();
        for nonce in 0..20 {
            let wakes = vec![fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox())];
            assert_eq!(
                post(&fixture.gateway, fixture.batch(wakes, nonce, now_ms()))
                    .await
                    .0,
                StatusCode::TOO_MANY_REQUESTS
            );
        }
        assert_eq!(fixture.gateway.limits().replay.len(), 0);
        let other = fixture.other_mailbox(6);
        let wakes = vec![other.wake(2, PushWakeClass::MESSAGE, other.mailbox())];
        assert_eq!(
            post(&other.gateway, other.batch(wakes, 1, now_ms()))
                .await
                .0,
            StatusCode::OK
        );
        assert!(
            fixture
                .gateway
                .limits()
                .unknown_ingress
                .take(
                    (),
                    &[UNKNOWN_INGRESS],
                    UNKNOWN_INGRESS.burst - 1.0,
                    Instant::now(),
                )
                .is_ok(),
            "only the other mailbox consumed ingress"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn exhausted_unknown_ingress_never_touches_mailbox_table() {
        let fixture = fixture();
        {
            let mut limits = fixture.gateway.limits();
            limits.mailboxes = Limiter::new(1);
            // A refilled bucket would be removed by a full-table scan.
            limits
                .mailboxes
                .take(
                    IrohEndpointId::from_bytes([99; 32]),
                    &fixture.gateway.unknown_mailbox_rates,
                    0.0,
                    Instant::now(),
                )
                .unwrap();
            limits
                .unknown_ingress
                .take(
                    (),
                    &[UNKNOWN_INGRESS],
                    UNKNOWN_INGRESS.burst,
                    Instant::now(),
                )
                .unwrap();
        }
        let wakes = vec![fixture.wake(1, PushWakeClass::MESSAGE, fixture.mailbox())];
        let body = fixture.batch(wakes, 1, now_ms());
        assert_eq!(
            post(&fixture.gateway, body.clone()).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        {
            let limits = fixture.gateway.limits();
            assert!(
                limits
                    .mailboxes
                    .contains_key(&IrohEndpointId::from_bytes([99; 32]))
            );
            assert!(!limits.mailboxes.contains_key(&fixture.mailbox()));
            assert_eq!(limits.replay.len(), 0);
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(post(&fixture.gateway, body).await.0, StatusCode::OK);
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
        assert_eq!(results, vec![PushWakeResult::RATE_LIMITED]);
        let other_voip = vec![fixture.apns_wake(2, 8, PushWakeClass::CALL)];
        let (_, results) = post(&fixture.gateway, fixture.batch(other_voip, 3, now_ms())).await;
        assert_eq!(results, vec![PushWakeResult::SENT]);
        assert_eq!(
            fixture.pushed.0.lock().unwrap().as_slice(),
            [PushWakeClass::CALL, PushWakeClass::CALL]
        );
    }

    /// M-04: by default a self-made mailbox key gets no provider budget at all,
    /// while an allowlisted mailbox is served.
    #[tokio::test]
    async fn an_unlisted_mailbox_is_refused_by_default() {
        let listed = fixture_with(LimitsSection::default(), &[6]).other_mailbox(6);
        let stranger = listed.other_mailbox(5);
        let wakes = vec![stranger.wake(1, PushWakeClass::MESSAGE, stranger.mailbox())];
        let (status, results) = post(&stranger.gateway, stranger.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(results.is_empty());
        assert_eq!(stranger.gateway.admission.used(), 0);
        assert_eq!(stranger.gateway.limits().replay.len(), 0);
        let wakes = vec![listed.wake(2, PushWakeClass::MESSAGE, listed.mailbox())];
        let (status, results) = post(&listed.gateway, listed.batch(wakes, 1, now_ms())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::SENT]);
        assert_eq!(listed.pushed.0.lock().unwrap().len(), 1);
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

    /// M-04: unlisted mailboxes hold one full batch in flight between them;
    /// the allowlisted mailboxes keep the rest of the global and provider pools.
    #[test]
    fn unlisted_mailboxes_never_take_the_listed_reserve() {
        let admission = Arc::new(Admission::default());
        let source = |marker: u8| IrohEndpointId::from_bytes([marker; 32]);
        let mut unlisted = admission.reserve(source(1), false, 64).unwrap();
        for permit in &mut unlisted {
            assert!(permit.provider(PushPlatform::FCM));
        }
        assert!(
            admission.reserve(source(2), false, 1).is_none(),
            "another fresh key finds the unlisted share spent"
        );
        let mut listed = Vec::new();
        for marker in 3..6 {
            listed.extend(admission.reserve(source(marker), true, 64).unwrap());
        }
        assert_eq!(admission.used(), 256);
        let fcm = listed
            .iter_mut()
            .map(|permit| permit.provider(PushPlatform::FCM))
            .filter(|admitted| *admitted)
            .count();
        assert_eq!(fcm, 64, "the FCM pool keeps 128 - 64 for listed mailboxes");
        drop(unlisted);
        assert!(admission.reserve(source(2), false, 64).is_some());
    }
}
