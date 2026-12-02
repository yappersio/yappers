use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::sync::Semaphore;

#[derive(Clone)]
struct OAuth {
    calls: Arc<AtomicUsize>,
    sends: Arc<AtomicUsize>,
    gate: Arc<Semaphore>,
    fail: Arc<AtomicBool>,
}
async fn oauth(State(state): State<OAuth>) -> Response {
    state.calls.fetch_add(1, Ordering::SeqCst);
    state.gate.acquire().await.unwrap().forget();
    if state.fail.load(Ordering::SeqCst) {
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    } else {
        (
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({"access_token":"shared", "expires_in":3600}).to_string(),
        )
            .into_response()
    }
}
async fn send(State(state): State<OAuth>) -> Response {
    state.sends.fetch_add(1, Ordering::SeqCst);
    ([(header::CONTENT_TYPE, "application/json")], "{}").into_response()
}
async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}
fn full(f: &Fixture, start: u8, nonce: u8) -> Bytes {
    f.batch(
        (0..64)
            .map(|n| f.wake(start + n, PushWakeClass::MESSAGE, f.mailbox()))
            .collect(),
        nonce,
        now_ms(),
    )
}

#[tokio::test]
async fn slow_failed_oauth_bounds_full_batches_and_recovers_without_a_renewal_stampede() {
    let state = OAuth {
        calls: Arc::default(),
        sends: Arc::default(),
        gate: Arc::new(Semaphore::new(0)),
        fail: Arc::new(AtomicBool::new(true)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/oauth", post_route(oauth))
        .route("/v1/projects/test/messages:send", post_route(send))
        .with_state(state.clone());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let fcm = crate::fcm::Fcm::new(
        "test".into(),
        crate::fcm::ServiceAccount {
            client_email: "fixture@example.invalid".into(),
            private_key: include_str!("../../fcm/testdata/oauth-test-key.pem").into(),
            token_uri: format!("{url}/oauth"),
        },
        Some(url),
    )
    .unwrap();
    // Allowlisted mailboxes: unlisted ones share only one batch in flight.
    let mut fixture = fixture_with(LimitsSection::default(), &[5, 6, 7, 8]);
    Arc::get_mut(&mut fixture.gateway).unwrap().pusher = Arc::new(crate::providers::Providers {
        apns: None,
        fcm: Some(Arc::new(fcm)),
    });
    let second = fixture.other_mailbox(6);
    let third = fixture.other_mailbox(7);
    let fourth = fixture.other_mailbox(8);
    let first_job = {
        let (gateway, body) = (Arc::clone(&fixture.gateway), full(&fixture, 0, 1));
        tokio::spawn(async move { post(&gateway, body).await })
    };
    until(|| state.calls.load(Ordering::SeqCst) == 1).await;
    let second_job = {
        let (gateway, body) = (Arc::clone(&fixture.gateway), full(&second, 64, 2));
        tokio::spawn(async move { post(&gateway, body).await })
    };
    until(|| fixture.gateway.admission.used() == 128).await;
    // Pinned mailboxes also hold the provider pool's pinned reserve (SRV-12).
    let third_job = {
        let (gateway, body) = (Arc::clone(&fixture.gateway), full(&third, 128, 3));
        tokio::spawn(async move { post(&gateway, body).await })
    };
    until(|| fixture.gateway.admission.used() == 192).await;
    let retry_body = full(&fourth, 192, 6);
    assert_eq!(
        post(&fixture.gateway, retry_body.clone()).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        post(&fixture.gateway, full(&fixture, 0, 4)).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(state.calls.load(Ordering::SeqCst), 1);
    state.gate.add_permits(1);
    for job in [first_job, second_job, third_job] {
        let (status, results) = job.await.unwrap();
        assert_eq!(status, StatusCode::OK);
        assert_eq!(results, vec![PushWakeResult::RETRY; 64]);
    }
    assert_eq!(fixture.gateway.admission.used(), 0);
    // Busy admission did not record the nonce or charge recipient rates.
    assert_eq!(
        post(&fixture.gateway, retry_body).await,
        (StatusCode::OK, vec![PushWakeResult::RETRY; 64])
    );
    assert_eq!(
        state.calls.load(Ordering::SeqCst),
        1,
        "failure shared and cached"
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    state.fail.store(false, Ordering::SeqCst);
    state.gate.add_permits(1);
    assert_eq!(
        // The same tokens again: their 3-second spacing has passed.
        post(&fixture.gateway, full(&fourth, 192, 5)).await,
        (StatusCode::OK, vec![PushWakeResult::SENT; 64])
    );
    assert_eq!(state.calls.load(Ordering::SeqCst), 2);
    assert_eq!(state.sends.load(Ordering::SeqCst), 64);
    server.abort();
}
fn post_route<H, T>(handler: H) -> axum::routing::MethodRouter<OAuth>
where
    H: axum::handler::Handler<T, OAuth>,
    T: 'static,
{
    axum::routing::post(handler)
}

struct Never;
impl Pusher for Never {
    fn push<'a>(&'a self, _: &'a PushRegistrationPlain, _: PushWakeClass) -> PushFuture<'a> {
        Box::pin(std::future::pending())
    }
}
#[tokio::test(start_paused = true)]
async fn whole_job_deadline_releases_every_permit() {
    let mut fixture = fixture();
    Arc::get_mut(&mut fixture.gateway).unwrap().pusher = Arc::new(Never);
    let start = Instant::now();
    assert_eq!(
        post(&fixture.gateway, full(&fixture, 0, 1)).await,
        (StatusCode::OK, vec![PushWakeResult::RETRY; 64])
    );
    assert_eq!(Instant::now() - start, WAKE_DEADLINE);
    assert_eq!(fixture.gateway.admission.used(), 0);
}
#[test]
fn global_source_and_provider_guards_remain_bounded() {
    let admission = Arc::new(Admission::default());
    let mut held = Vec::new();
    for (source, platform) in [
        (1, PushPlatform::FCM),
        (2, PushPlatform::FCM),
        (3, PushPlatform::APNS),
        (4, PushPlatform::APNS),
    ] {
        let id = IrohEndpointId::from_bytes([source; 32]);
        let mut permits = admission.reserve(id, Tier::Proven, 64).unwrap();
        assert!(admission.reserve(id, Tier::Proven, 1).is_none());
        for permit in &mut permits {
            assert!(permit.provider(platform));
        }
        held.extend(permits);
    }
    assert_eq!(admission.used(), 256);
    assert!(
        admission
            .reserve(IrohEndpointId::from_bytes([5; 32]), Tier::Proven, 1)
            .is_none()
    );
    drop(held);
    assert_eq!(admission.used(), 0);
    assert!(
        admission
            .reserve(IrohEndpointId::from_bytes([5; 32]), Tier::Proven, 64)
            .is_some()
    );
}
