//! `POST /v1/wake`: checks a mailbox's signed batch (signature, freshness,
//! replay, the mailbox's rate), then opens each registration with the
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

use crate::{
    config::{LimitsSection, MailboxRate},
    limits::{Limiter, Rate, ReplayWindow},
    providers::Pusher,
};

/// How far a batch's issue time may be from the gateway's clock.
const MAX_CLOCK_SKEW_MS: u64 = 60_000;
const REPLAY_WINDOW: Duration = Duration::from_secs(120);
const REPLAY_CAPACITY: usize = 200_000;
const MAILBOX_CAPACITY: usize = 100_000;
const TOKEN_CAPACITY: usize = 1_000_000;
const CONTENT_TYPE: &str = "application/x-hub-postcard";

pub struct Gateway {
    keys: Vec<PushGatewaySecret>,
    pusher: Arc<dyn Pusher>,
    mailbox_rates: HashMap<IrohEndpointId, [Rate; 1]>,
    unknown_mailbox_rates: [Rate; 2],
    message_rates: [Rate; 2],
    call_rates: [Rate; 2],
    state: Mutex<Limits>,
}

struct Limits {
    replay: ReplayWindow,
    mailboxes: Limiter<IrohEndpointId>,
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
                replay: ReplayWindow::new(REPLAY_WINDOW, REPLAY_CAPACITY),
                mailboxes: Limiter::new(MAILBOX_CAPACITY),
                tokens: Limiter::new(TOKEN_CAPACITY),
            }),
        }
    }

    fn limits(&self) -> std::sync::MutexGuard<'_, Limits> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// One wake from `mailbox`.
    async fn wake(&self, mailbox: IrohEndpointId, wake: PushWake) -> PushWakeResult {
        let Some(key) = self
            .keys
            .iter()
            .find(|key| key.key_id() == wake.registration.gateway_key_id)
        else {
            return PushWakeResult::GONE;
        };
        let Ok(registration) = open_push_registration(key, mailbox, &wake.registration) else {
            return PushWakeResult::REJECTED;
        };
        let class = match wake.class {
            PushWakeClass::NONE => return PushWakeResult::SENT,
            PushWakeClass::CALL => PushWakeClass::CALL,
            _ => PushWakeClass::MESSAGE,
        };
        let token_key = *blake3::Hasher::new()
            .update(&[class.0])
            .update(registration.token.as_slice())
            .finalize()
            .as_bytes();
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
    (status, reason).into_response()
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
    let wakes = batch.wakes.into_inner();
    {
        let now = Instant::now();
        let mut limits = gateway.limits();
        if !limits.replay.first_use(batch.nonce, now) {
            return refuse(StatusCode::CONFLICT, "replayed batch");
        }
        let rates: &[Rate] = match gateway.mailbox_rates.get(&mailbox) {
            Some(rates) => rates,
            None => &gateway.unknown_mailbox_rates,
        };
        if let Err(wait) = limits
            .mailboxes
            .take(mailbox, rates, wakes.len() as f64, now)
        {
            let seconds = wait.as_secs().saturating_add(1).to_string();
            return (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::RETRY_AFTER, seconds)],
                "mailbox rate",
            )
                .into_response();
        }
    }
    let mut tasks = tokio::task::JoinSet::new();
    for (index, wake) in wakes.into_iter().enumerate() {
        let gateway = Arc::clone(&gateway);
        tasks.spawn(async move { (index, gateway.wake(mailbox, wake).await) });
    }
    let mut results = vec![PushWakeResult::RETRY; tasks.len()];
    while let Some(done) = tasks.join_next().await {
        if let Ok((index, result)) = done {
            results[index] = result;
        }
    }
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

    fn fixture() -> Fixture {
        let secret = PushGatewaySecret::generate(&mut OsEntropy).unwrap();
        let key = secret.public_key();
        let pushed = Arc::new(Counting::default());
        let gateway = Arc::new(Gateway::new(
            vec![secret],
            Arc::clone(&pushed) as Arc<dyn Pusher>,
            LimitsSection::default(),
            &[],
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
}
