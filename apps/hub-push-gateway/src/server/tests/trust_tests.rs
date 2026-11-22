//! Dynamic store trust: introductions, forged stores, blocks, pins and full
//! tables.
use super::*;
use hub_core::mailbox::service::OPTIONAL_PUSH;

fn one_wake(fixture: &Fixture, token: u8, nonce: u8) -> Bytes {
    fixture.batch(
        vec![fixture.wake(token, PushWakeClass::MESSAGE, fixture.mailbox())],
        nonce,
        now_ms(),
    )
}

/// A store no config names introduces itself through the HTTP route and is
/// served at once.
#[tokio::test]
async fn a_new_unlisted_validly_signed_store_gets_push() {
    let fixture = fixture_with(LimitsSection::default(), &[]);
    let (status, _) = post(&fixture.gateway, one_wake(&fixture, 1, 1)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "not introduced yet");
    let response = introduce(
        State(Arc::clone(&fixture.gateway)),
        Bytes::from(fixture.description(OPTIONAL_PUSH, now_ms())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let (status, results) = post(&fixture.gateway, one_wake(&fixture, 1, 2)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(results, vec![PushWakeResult::SENT]);
    assert_eq!(fixture.pushed.0.lock().unwrap().len(), 1);
}

/// Forged, stale or push-less descriptions are refused, and a batch from an
/// endpoint no valid description names is refused before any work.
#[tokio::test]
async fn a_forged_store_is_refused() {
    let fixture = fixture_with(LimitsSection::default(), &[]);
    let mut forged = fixture.description(OPTIONAL_PUSH, now_ms());
    let middle = forged.len() / 2;
    forged[middle] ^= 1;
    assert_ne!(
        take_introduction(&fixture.gateway, &forged).status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        take_introduction(&fixture.gateway, b"garbage").status(),
        StatusCode::BAD_REQUEST
    );
    let day = hub_crypto::mailbox::DESCRIPTOR_LIFETIME_MS;
    assert_eq!(
        take_introduction(
            &fixture.gateway,
            &fixture.description(OPTIONAL_PUSH, now_ms() - day - 1)
        )
        .status(),
        StatusCode::BAD_REQUEST,
        "expired"
    );
    assert_eq!(
        take_introduction(&fixture.gateway, &fixture.description(0, now_ms())).status(),
        StatusCode::FORBIDDEN,
        "push not offered"
    );
    assert_eq!(fixture.gateway.limits().introductions.len(), 0);
    let (status, _) = post(&fixture.gateway, one_wake(&fixture, 1, 1)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Another key claiming the introduced endpoint cannot sign its batches.
    let real = fixture.introduced();
    let impostor = real.other_mailbox(9);
    let body = encode_canonical_body(&hub_core::push::PushWakeBatchBody {
        version: WireVersion::new(),
        mailbox_endpoint_id: real.mailbox(),
        issued_at_ms: now_ms(),
        nonce: [1; 16],
        wakes: BoundedVec::new(vec![real.wake(1, PushWakeClass::MESSAGE, real.mailbox())]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let signature =
        ed25519_dalek::Signer::sign(&impostor.signer, &push_wake_batch_signing_message(&body));
    let signed = encode_canonical_body(&SignedPushWakeBatch {
        version: WireVersion::new(),
        body: BoundedBytes::new(body).unwrap(),
        signature: Ed25519Signature::from_bytes(signature.to_bytes()),
    })
    .unwrap();
    assert_eq!(
        post(&real.gateway, Bytes::from(signed)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        real.gateway
            .opened
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(real.gateway.admission.used(), 0);
    assert_eq!(real.gateway.limits().replay.len(), 0);
    assert!(real.pushed.0.lock().unwrap().is_empty());
}

/// A pinned mailbox is served with no introduction, at its own rate, as
/// before; a blocked one is refused even with a valid description.
#[tokio::test]
async fn pinned_stores_work_unchanged_and_blocked_ones_are_refused() {
    let secret = PushGatewaySecret::generate(&mut OsEntropy).unwrap();
    let key = secret.public_key();
    let pushed = Arc::new(Counting::default());
    let pinned = ed25519_dalek::SigningKey::from_bytes(&[6; 32]);
    let blocked = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    let id = |signer: &ed25519_dalek::SigningKey| {
        IrohEndpointId::from_bytes(signer.verifying_key().to_bytes())
    };
    let gateway = Arc::new(Gateway::new(
        vec![secret],
        Arc::clone(&pushed) as Arc<dyn Pusher>,
        LimitsSection::default(),
        &[
            (
                id(&pinned),
                MailboxRate {
                    per_second: 200,
                    burst: 400,
                    block: false,
                },
            ),
            (
                id(&blocked),
                MailboxRate {
                    per_second: 0,
                    burst: 0,
                    block: true,
                },
            ),
        ],
    ));
    let fixture = |signer| Fixture {
        gateway: Arc::clone(&gateway),
        pushed: Arc::clone(&pushed),
        signer,
        key,
    };
    let pinned = fixture(pinned);
    let wakes = (0..64)
        .map(|token| pinned.wake(token, PushWakeClass::MESSAGE, pinned.mailbox()))
        .collect();
    let (status, results) = post(&gateway, pinned.batch(wakes, 1, now_ms())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(results, vec![PushWakeResult::SENT; 64]);
    let wakes = (64..128)
        .map(|token| pinned.wake(token, PushWakeClass::MESSAGE, pinned.mailbox()))
        .collect();
    assert_eq!(
        post(&gateway, pinned.batch(wakes, 2, now_ms())).await.0,
        StatusCode::OK,
        "the pin's burst of 400 is its own"
    );
    let blocked = fixture(blocked);
    assert_eq!(blocked.introduce(), StatusCode::FORBIDDEN);
    assert_eq!(
        post(&gateway, one_wake(&blocked, 1, 1)).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(pushed.0.lock().unwrap().len(), 128);
}

/// Every table full: introductions, store budgets, tokens and the replay
/// window evict instead of refusing, and an evicted store introduces itself
/// again and is served.
#[tokio::test]
async fn full_tables_evict_instead_of_refusing() {
    let fixture = fixture_with(LimitsSection::default(), &[]);
    {
        let mut limits = fixture.gateway.limits();
        limits.introductions = Lru::new(2);
        limits.stores = Lru::new(2);
        limits.tokens = Limiter::new(2);
        limits.replay = ReplayWindow::new(REPLAY_WINDOW, 2, 2);
    }
    let stores: Vec<_> = (10..13)
        .map(|marker| fixture.other_mailbox(marker).introduced())
        .collect();
    assert_eq!(fixture.gateway.limits().introductions.len(), 2);
    // The first store's introduction was evicted: it is asked to introduce
    // itself again, then served.
    assert_eq!(
        post(&fixture.gateway, one_wake(&stores[0], 1, 1)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut token = 0;
    for (round, store) in stores.iter().chain(stores.iter()).enumerate() {
        assert_eq!(store.introduce(), StatusCode::NO_CONTENT);
        token += 1;
        let nonce = u8::try_from(round + 2).unwrap();
        let (status, results) = post(&fixture.gateway, one_wake(store, token, nonce)).await;
        assert_eq!(status, StatusCode::OK, "round {round}");
        assert_eq!(results, vec![PushWakeResult::SENT], "round {round}");
    }
    let limits = fixture.gateway.limits();
    assert_eq!(limits.stores.len(), 2);
    assert_eq!(limits.replay.len(), 2);
    assert_eq!(fixture.pushed.0.lock().unwrap().len(), 6);
}

/// Accepted wakes make a store proven: its batches use the trusted in-flight
/// capacity and its budget grows past one batch.
#[tokio::test(start_paused = true)]
async fn a_store_earns_a_larger_budget_with_accepted_wakes() {
    let fixture = fixture();
    let mut nonce = 0_u8;
    for round in 0..2_u8 {
        let wakes = (0..64)
            .map(|token| {
                fixture.wake(
                    round * 64 + token,
                    PushWakeClass::MESSAGE,
                    fixture.mailbox(),
                )
            })
            .collect();
        nonce += 1;
        let (status, _) = post(&fixture.gateway, fixture.batch(wakes, nonce, now_ms())).await;
        assert_eq!(status, StatusCode::OK, "round {round}");
        // A new store refills one wake a second.
        tokio::time::advance(Duration::from_secs(64)).await;
    }
    let store = fixture
        .gateway
        .limits()
        .introductions
        .peek(&fixture.mailbox())
        .unwrap()
        .0;
    let limits = fixture.gateway.limits();
    let budget = limits.stores.peek(&store).unwrap();
    assert!(budget.proven());
    assert!(budget.rate().burst >= 128.0);
}
