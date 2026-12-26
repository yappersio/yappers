//! Security review M1, M3, L4: rotations, revokes and republish passes that
//! interleave with a publish in flight keep the book whole; a code that
//! leaves the book is retired at once; a fresh lookup ticket is not resealed.
use super::*;
use hub_core::ids::RoomOperationId;

/// A registry over memory whose publishes wait, once `hold` is set and past
/// the first `free` of them, until [`GateRegistry::release`]; `entered` says one is waiting. What lets a test
/// put a rotation, a revoke or a pass in the middle of a publish.
struct GateRegistry {
    inner: MemoryShortCodeRegistry,
    hold: AtomicBool,
    free: std::sync::atomic::AtomicUsize,
    entered: tokio::sync::Notify,
    open: tokio::sync::Semaphore,
}

impl Default for GateRegistry {
    fn default() -> Self {
        Self {
            inner: MemoryShortCodeRegistry::default(),
            hold: AtomicBool::new(false),
            free: std::sync::atomic::AtomicUsize::new(0),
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
            let waits = self.hold.load(Ordering::Acquire)
                && self
                    .free
                    .fetch_update(Ordering::AcqRel, Ordering::Acquire, |free| {
                        free.checked_sub(1)
                    })
                    .is_err();
            if waits {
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

/// The short code is what Home shows at a start. While the start's pass is still writing the
/// permanent code, or a first ask makes one, whoever asks for the short code has it: the pass
/// wrote it first, and a rotation of it writes only its own records.
#[tokio::test]
async fn the_short_code_does_not_wait_for_the_other_codes_records() {
    let alice = local_account(ALICE_WORDS, "short-code-alone", 107).await;
    let invite = alice.published_invite();
    let codes = alice.app.short_codes();
    let memory = MemoryShortCodeRegistry::default();
    let short = codes.friend_code(&memory, &invite, NOW_MS).await.unwrap();
    codes
        .permanent_friend_code(&memory, &invite, NOW_MS)
        .await
        .unwrap();

    let registry = Arc::new(GateRegistry::default());
    registry.free.store(2, Ordering::Release);
    registry.hold.store(true, Ordering::Release);
    let passing = tokio::spawn({
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        async move { app.short_codes().republish(registry.as_ref(), NOW_MS).await }
    });
    registry.entered.notified().await;
    let within = std::time::Duration::from_secs(10);
    let asked = tokio::time::timeout(within, codes.friend_code(&memory, &invite, NOW_MS))
        .await
        .expect("the short code waited for the permanent one");
    assert_eq!(asked, Ok(short.clone()));
    let rotated = tokio::time::timeout(within, codes.rotate_friend_code(&memory, &invite, NOW_MS))
        .await
        .expect("a new short code waited for the permanent one")
        .unwrap();
    assert_ne!(rotated, short);
    registry.release();
    let report = passing.await.unwrap().unwrap();
    assert_eq!((report.published, report.failed), (2, 0));
    assert_eq!(codes.current_friend_code(NOW_MS), Ok(Some(rotated)));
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
                .create_space_code(registry.as_ref(), &join_link_text(0x51), None, None, NOW_MS)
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
        .create_space_code(&registry, &link, None, None, NOW_MS)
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
    // The lookup code and its short code.
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 1).await, Ok(2));
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &shared.code.encode(), NOW_MS + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    let other = codes
        .create_space_code(&registry, &join_link_text(0x53), None, None, NOW_MS)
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
        .create_space_code(&registry, &join_link_text(0x54), None, None, NOW_MS)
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
        .create_space_code(&registry, &join_link_text(0x55), None, None, fast)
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
        .create_space_code(&registry, &join_link_text(0x56), None, None, NOW_MS)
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
    // The lookup code and its short code, both kept in the book across the restart.
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 1).await, Ok(2));
    assert_eq!(
        codes
            .resolve(&registry, &shared.code.encode(), NOW_MS + 2)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 3).await, Ok(0));
}

/// REL-18: a holder of a revoked code who captured its records before the revoke writes them
/// back over the retirement: a later pass reads the code back and writes the retirement again,
/// so the code never opens to the link it stood for.
#[tokio::test]
async fn a_revoked_code_written_back_by_a_holder_is_retired_again() {
    let alice = local_account(ALICE_WORDS, "rel18-revive", 121).await;
    let bob = local_account(BOB_WORDS, "rel18-revive-bob", 123).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let shared = codes
        .create_space_code(&registry, &join_link_text(0x57), None, None, NOW_MS)
        .await
        .unwrap();
    let mut captured = Vec::new();
    for index in 0..8_u8 {
        let seed = shared.code.record_seed(index);
        if let Some(chunk) = registry.resolve(&seed).await.unwrap() {
            captured.push((seed, chunk));
        }
    }
    assert!(!captured.is_empty());
    assert_eq!(codes.revoke_space_code(&shared.code), Ok(true));
    assert_eq!(codes.retire_pending(&registry, NOW_MS + 1).await, Ok(2));
    for (seed, chunk) in &captured {
        registry.publish(seed, chunk).await.unwrap();
    }
    codes.republish(&registry, NOW_MS + 2).await.unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &shared.code.encode(), NOW_MS + 3)
            .await,
        Err(ShortCodeUseError::NotFound),
        "a revoked code written back by a holder must not open again"
    );
}

/// NET-5 (never-brick): two creates that both read 63 live codes before their publishes must
/// not keep 65: the second is refused `TooManyCodes`, and the book still opens after a restart.
#[tokio::test]
async fn two_racing_creates_at_the_limit_keep_the_book_readable() {
    let alice = local_account(ALICE_WORDS, "net5-race", 119).await;
    let registry = Arc::new(GateRegistry::default());
    let codes = alice.app.short_codes();
    for room in 0..u8::try_from(super::super::MAX_SPACE_CODES - 1).unwrap() {
        codes
            .create_space_code(registry.as_ref(), &join_link_text(room), None, None, NOW_MS)
            .await
            .unwrap();
    }
    registry.hold.store(true, Ordering::Release);
    let create = |room: u8| {
        let app = Arc::clone(&alice.app);
        let registry = Arc::clone(&registry);
        tokio::spawn(async move {
            app.short_codes()
                .create_space_code(registry.as_ref(), &join_link_text(room), None, None, NOW_MS)
                .await
        })
    };
    let first = create(0xa0);
    registry.entered.notified().await;
    let second = create(0xa1);
    registry.entered.notified().await;
    registry.release();
    let results = [first.await.unwrap(), second.await.unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results.contains(&Err(ShortCodeUseError::TooManyCodes)));

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened.short_codes().has_codes().unwrap(),
        "the book still opens"
    );
}

/// NET-5 (never-brick): a book whose seal opens but whose contents are damaged keeps its
/// publisher seed (so the permanent codes stay the same) and every entry read before the
/// damage; the damaged file is kept aside and the book works again.
#[tokio::test]
async fn a_damaged_book_keeps_its_publisher_seed_and_works_again() {
    let alice = local_account(ALICE_WORDS, "net5-salvage", 121).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    codes
        .create_space_code(&registry, &join_link_text(0x57), None, None, NOW_MS)
        .await
        .unwrap();
    let seed = codes
        .book()
        .unwrap()
        .as_ref()
        .unwrap()
        .publisher
        .as_ref()
        .unwrap()
        .seed();
    let path = codes.book_path();
    let files = codes.sealed_files();
    let mut bytes = files
        .read(&path, super::super::book::BOOK_PURPOSE)
        .unwrap()
        .unwrap()
        .to_vec();
    bytes.extend_from_slice(&[0xff; 3]);
    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    files
        .write(&path, super::super::book::BOOK_PURPOSE, &bytes)
        .unwrap();

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    let salvaged = codes
        .book()
        .unwrap()
        .as_ref()
        .unwrap()
        .publisher
        .as_ref()
        .unwrap()
        .seed();
    assert_eq!(*salvaged, *seed, "the publisher seed is kept");
    assert!(path.with_file_name("short-codes.v1.damaged").is_file());
    codes
        .create_space_code(&registry, &join_link_text(0x58), None, None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        codes
            .space_codes(RoomId::from_bytes([0x58; 32]), NOW_MS)
            .unwrap()
            .len(),
        1
    );
}

/// NET-5: a book whose seal does not open is kept aside and short codes start again empty
/// instead of failing every call.
#[tokio::test]
async fn a_book_that_does_not_open_is_kept_aside_and_codes_work_again() {
    let alice = local_account(ALICE_WORDS, "net5-unsealed", 123).await;
    let registry = MemoryShortCodeRegistry::default();
    let path = alice.app.short_codes().book_path();
    std::fs::write(&path, b"not a sealed book").unwrap();
    let codes = alice.app.short_codes();
    codes
        .create_space_code(&registry, &join_link_text(0x59), None, None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(path.with_file_name("short-codes.v1.damaged")).unwrap(),
        b"not a sealed book"
    );
}
