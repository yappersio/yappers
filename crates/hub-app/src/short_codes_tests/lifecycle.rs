//! Security review M1, M3, L4: rotations, revokes and republish passes that
//! interleave with a publish in flight keep the book whole; a code that
//! leaves the book is retired at once; a fresh lookup ticket is not resealed.
use super::*;
use hub_core::ids::RoomOperationId;

/// A registry over memory whose publishes wait, once `hold` is set, until
/// [`GateRegistry::release`]; `entered` says one is waiting. What lets a test
/// put a rotation, a revoke or a pass in the middle of a publish.
struct GateRegistry {
    inner: MemoryShortCodeRegistry,
    hold: AtomicBool,
    entered: tokio::sync::Notify,
    open: tokio::sync::Semaphore,
}

impl Default for GateRegistry {
    fn default() -> Self {
        Self {
            inner: MemoryShortCodeRegistry::default(),
            hold: AtomicBool::new(false),
            entered: tokio::sync::Notify::new(),
            open: tokio::sync::Semaphore::new(0),
        }
    }
}

impl GateRegistry {
    fn release(&self) {
        self.hold.store(false, Ordering::Release);
        self.open.add_permits(1 << 20);
    }
}

impl ShortCodeRegistry for GateRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            if self.hold.load(Ordering::Acquire) {
                self.entered.notify_one();
                drop(self.open.acquire().await);
            }
            self.inner.publish(seed, payload).await
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        self.inner.resolve(seed)
    }
}

/// M1: a rotation that starts while the short code's ask is publishing
/// waits for it, and neither undoes the other: only the new permanent secret
/// is kept, the old code reads as no record, and the short code stays.
#[tokio::test]
async fn a_rotation_and_a_concurrent_short_code_ask_keep_both_changes() {
    let alice = local_account(ALICE_WORDS, "m1-rotate-ask", 101).await;
    let registry = Arc::new(GateRegistry::default());
    let invite = alice.published_invite();
    let codes = alice.app.short_codes();
    let old = codes
        .permanent_friend_code(registry.as_ref(), &invite, NOW_MS)
        .await
        .unwrap();
    registry.hold.store(true, Ordering::Release);
    let asking = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        let invite = invite.clone();
        async move {
            app.short_codes()
                .friend_code(registry.as_ref(), &invite, NOW_MS)
                .await
        }
    });
    registry.entered.notified().await;
    let rotating = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        let invite = invite.clone();
        async move {
            app.short_codes()
                .rotate_permanent_friend_code(registry.as_ref(), &invite, NOW_MS + 1)
                .await
        }
    });
    tokio::task::yield_now().await;
    registry.release();
    let short = asking.await.unwrap().unwrap();
    let rotated = rotating.await.unwrap().unwrap();
    assert_ne!(rotated, old);
    assert_eq!(codes.current_permanent_friend_code(), Ok(Some(rotated)));
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(short)));
    assert_eq!(
        codes
            .resolve(registry.as_ref(), &old.encode(), NOW_MS + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert!(
        codes
            .resolve(registry.as_ref(), &rotated.encode(), NOW_MS + 2)
            .await
            .is_ok()
    );
}

/// M1: a republish pass in flight when a rotation starts does not publish
/// the old code again after its retirement, nor keep its secret.
#[tokio::test]
async fn a_rotation_during_a_republish_pass_is_not_undone() {
    let alice = local_account(ALICE_WORDS, "m1-rotate-pass", 103).await;
    let registry = Arc::new(GateRegistry::default());
    let invite = alice.published_invite();
    let codes = alice.app.short_codes();
    let old = codes
        .permanent_friend_code(registry.as_ref(), &invite, NOW_MS)
        .await
        .unwrap();
    registry.hold.store(true, Ordering::Release);
    let passing = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        async move { app.short_codes().republish(registry.as_ref(), NOW_MS).await }
    });
    registry.entered.notified().await;
    let rotating = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        let invite = invite.clone();
        async move {
            app.short_codes()
                .rotate_permanent_friend_code(registry.as_ref(), &invite, NOW_MS + 1)
                .await
        }
    });
    tokio::task::yield_now().await;
    registry.release();
    passing.await.unwrap().unwrap();
    let rotated = rotating.await.unwrap().unwrap();
    // Another pass after both still publishes only the new code.
    codes
        .republish(registry.as_ref(), NOW_MS + 2)
        .await
        .unwrap();
    assert_eq!(codes.current_permanent_friend_code(), Ok(Some(rotated)));
    assert_eq!(
        codes
            .resolve(registry.as_ref(), &old.encode(), NOW_MS + 3)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert!(
        codes
            .resolve(registry.as_ref(), &rotated.encode(), NOW_MS + 3)
            .await
            .is_ok()
    );
}

/// M1: a Space code whose link's codes are revoked while it is being made
/// is refused `Revoked`, not kept, and nothing republishes it.
#[tokio::test]
async fn a_space_code_revoked_while_it_is_made_is_not_kept() {
    let alice = local_account(ALICE_WORDS, "m1-revoke-create", 105).await;
    let registry = Arc::new(GateRegistry::default());
    registry.hold.store(true, Ordering::Release);
    let room_id = RoomId::from_bytes([0x51; 32]);
    let creating = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        async move {
            app.short_codes()
                .create_space_code(registry.as_ref(), &join_link_text(0x51), None, NOW_MS)
                .await
        }
    });
    registry.entered.notified().await;
    let codes = alice.app.short_codes();
    assert_eq!(
        codes.forget_invite(room_id, RoomOperationId::from_bytes([0x6e; 32])),
        Ok(false)
    );
    registry.release();
    assert_eq!(creating.await.unwrap(), Err(ShortCodeUseError::Revoked));
    assert!(codes.space_codes(room_id, NOW_MS).unwrap().is_empty());
    let report = codes
        .republish(registry.as_ref(), NOW_MS + 1)
        .await
        .unwrap();
    assert_eq!(report.published, 0);
}

/// M3: revoking a Space code retires it at once: it reads as no record
/// while the link it stood for is still valid; so does a code whose invite
/// was cancelled.
#[tokio::test]
async fn a_revoked_space_code_reads_as_no_record_at_once() {
    let alice = local_account(ALICE_WORDS, "m3-revoke", 107).await;
    let bob = local_account(BOB_WORDS, "m3-revoke-bob", 109).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let link = join_link_text(0x52);
    let shared = codes
        .create_space_code(&registry, &link, None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &shared.code.encode(), NOW_MS)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { link_text: link })
    );
    assert_eq!(codes.revoke_space_code(&shared.code), Ok(true));
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 1).await, Ok(1));
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &shared.code.encode(), NOW_MS + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    let other = codes
        .create_space_code(&registry, &join_link_text(0x53), None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        codes.forget_invite(
            RoomId::from_bytes([0x53; 32]),
            RoomOperationId::from_bytes([0x6e; 32])
        ),
        Ok(true)
    );
    // The republisher's pass writes what waits.
    codes.republish(&registry, NOW_MS + 3).await.unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &other.code.encode(), NOW_MS + 4)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
}

/// L4 and M4: a periodic pass does not reseal a Space code whose ticket is
/// fresh and reads back, and reseals one it finds overwritten.
#[tokio::test]
async fn a_pass_reseals_only_a_stale_or_overwritten_space_code() {
    let alice = local_account(ALICE_WORDS, "l4-reseal", 111).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let shared = codes
        .create_space_code(&registry, &join_link_text(0x54), None, NOW_MS)
        .await
        .unwrap();
    let held = u64::try_from(crate::short_codes::SHORT_CODE_REPUBLISH_EVERY.as_millis()).unwrap();
    let (report, _) = codes
        .republish_selected(&registry, NOW_MS + 60_000, None, held)
        .await
        .unwrap();
    assert_eq!(report.published, 0, "a fresh ticket that reads back stays");

    // A holder overwrites record 0 with garbage: the next pass rewrites it.
    registry
        .publish(&shared.code.record_seed(0), &[1, 7, 7, 7])
        .await
        .unwrap();
    let (report, _) = codes
        .republish_selected(&registry, NOW_MS + 120_000, None, held)
        .await
        .unwrap();
    assert_eq!(report.published, 1);
    assert!(
        codes
            .resolve(&registry, &shared.code.encode(), NOW_MS + 120_001)
            .await
            .is_ok()
    );

    // Once less than five days of the ticket are left, a pass reseals it.
    let late = NOW_MS + 3 * DAY_MS;
    let (report, _) = codes
        .republish_selected(&registry, late, None, held)
        .await
        .unwrap();
    assert_eq!(report.published, 1);
}

/// N1: a publisher whose raw clock runs two hours fast: its codes resolve at
/// once for a resolver on time, and its own pass reads them back as its own
/// and writes nothing.
#[tokio::test]
async fn a_fast_publisher_clock_keeps_its_codes_resolvable() {
    let alice = local_account(ALICE_WORDS, "n1-fast-clock", 113).await;
    let bob = local_account(BOB_WORDS, "n1-fast-clock-bob", 115).await;
    let registry = MemoryShortCodeRegistry::default();
    let fast = NOW_MS + 2 * 60 * 60 * 1_000;
    let codes = alice.app.short_codes();
    let permanent = codes
        .permanent_friend_code(&registry, &alice.published_invite(), fast)
        .await
        .unwrap();
    let space = codes
        .create_space_code(&registry, &join_link_text(0x55), None, fast)
        .await
        .unwrap();
    for code in [permanent, space.code] {
        assert!(
            bob.app
                .short_codes()
                .resolve(&registry, &code.encode(), NOW_MS)
                .await
                .is_ok()
        );
    }
    let held = u64::try_from(crate::short_codes::SHORT_CODE_REPUBLISH_EVERY.as_millis()).unwrap();
    let (report, _) = codes
        .republish_selected(&registry, fast + 60_000, None, held)
        .await
        .unwrap();
    assert_eq!(
        report.published, 0,
        "its own fresh tickets read back as its own"
    );
}

/// N6: a retirement waiting when the app stops is kept in the book and
/// written after the next start.
#[tokio::test]
async fn a_pending_retirement_survives_a_restart() {
    let alice = local_account(ALICE_WORDS, "n6-restart", 117).await;
    let registry = MemoryShortCodeRegistry::default();
    let shared = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x56), None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        alice.app.short_codes().revoke_space_code(&shared.code),
        Ok(true)
    );
    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert!(codes.has_codes().unwrap());
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 1).await, Ok(1));
    assert_eq!(
        codes
            .resolve(&registry, &shared.code.encode(), NOW_MS + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 3).await, Ok(0));
}
