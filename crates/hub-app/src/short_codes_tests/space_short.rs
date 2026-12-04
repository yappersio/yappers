//! Item 6 (owner, 2026-12-04): a Space code's 10-character short code lives
//! the lifetime picked when it is made -- a day, a week, a month or until
//! revoked -- is republished while it lives on the lookup code's reseal
//! window, rotates on demand, and is retired with its Space code.
use super::*;
use crate::{SpaceShortCode, SpaceShortCodeLifetime};

/// A registry over memory that counts its writes.
#[derive(Default)]
struct CountRegistry {
    inner: MemoryShortCodeRegistry,
    writes: AtomicUsize,
}

impl ShortCodeRegistry for CountRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.inner.publish(seed, payload)
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        self.inner.resolve(seed)
    }
}

fn short_text(shared: &SpaceShortCode) -> String {
    shared
        .short
        .as_ref()
        .expect("a live short code")
        .code
        .clone()
}

/// Each lifetime makes a short code that ends when it should and resolves,
/// for someone else, to the very join link the lookup code stands for.
#[tokio::test]
async fn a_space_short_code_lives_the_lifetime_picked() {
    let alice = local_account(ALICE_WORDS, "item6-lifetimes-alice", 61).await;
    let bob = local_account(BOB_WORDS, "item6-lifetimes-bob", 62).await;
    let registry = MemoryShortCodeRegistry::default();
    let cases = [
        (0x71, SpaceShortCodeLifetime::Day, Some(NOW_MS + DAY_MS)),
        (
            0x72,
            SpaceShortCodeLifetime::Week,
            Some(NOW_MS + 7 * DAY_MS),
        ),
        (
            0x73,
            SpaceShortCodeLifetime::Month,
            Some(NOW_MS + 30 * DAY_MS),
        ),
        (0x74, SpaceShortCodeLifetime::Never, None),
    ];
    for (room, lifetime, ends) in cases {
        let shared = alice
            .app
            .short_codes()
            .create_space_code(
                &registry,
                &join_link_text(room),
                None,
                Some(lifetime),
                NOW_MS,
            )
            .await
            .unwrap();
        let short = shared.short.clone().expect("a short code is made");
        assert_eq!(short.lifetime, lifetime);
        assert_eq!(short.ends_at_ms, ends);
        assert_eq!(shared.short_lifetime, Some(lifetime));
        assert_eq!(
            bob.app
                .short_codes()
                .resolve(&registry, &short.code, NOW_MS + 1)
                .await,
            Ok(ResolvedShortCode::SpaceJoin {
                link_text: join_link_text(room)
            })
        );
    }
    // Without a lifetime asked for, a new short code lives a week.
    let default = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x75), None, None, NOW_MS)
        .await
        .unwrap();
    assert_eq!(default.short_lifetime, Some(SpaceShortCodeLifetime::Week));
}

/// A day's short code stops resolving at its end while the lookup code goes
/// on; the Space code then shows no short code but keeps its lifetime, and
/// asking for the code again makes a new short code of that lifetime.
#[tokio::test]
async fn an_ended_short_code_stops_and_a_new_one_keeps_its_lifetime() {
    let alice = local_account(ALICE_WORDS, "item6-expiry-alice", 63).await;
    let bob = local_account(BOB_WORDS, "item6-expiry-bob", 64).await;
    let registry = MemoryShortCodeRegistry::default();
    let link = join_link_text(0x76);
    let shared = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &link,
            None,
            Some(SpaceShortCodeLifetime::Day),
            NOW_MS,
        )
        .await
        .unwrap();
    let old = short_text(&shared);
    let later = NOW_MS + DAY_MS;
    alice
        .app
        .short_codes()
        .republish(&registry, later)
        .await
        .unwrap();
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &old, later)
            .await
            .is_err()
    );
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &shared.code.encode(), later)
            .await,
        Ok(ResolvedShortCode::SpaceJoin {
            link_text: link.clone()
        })
    );
    let now_shown = alice
        .app
        .short_codes()
        .space_code(&shared.code, later)
        .unwrap()
        .unwrap();
    assert_eq!(now_shown.short, None);
    assert_eq!(now_shown.short_lifetime, Some(SpaceShortCodeLifetime::Day));

    let again = alice
        .app
        .short_codes()
        .create_space_code(&registry, &link, None, None, later)
        .await
        .unwrap();
    assert_eq!(again.code, shared.code);
    let renewed = again.short.clone().unwrap();
    assert_ne!(renewed.code, old);
    assert_eq!(renewed.lifetime, SpaceShortCodeLifetime::Day);
    assert_eq!(renewed.ends_at_ms, Some(later + DAY_MS));
}

/// A short code that never ends is kept across a restart and republished
/// long after a week, each ticket sealed for at most a week; between
/// reseals a pass that reads it back intact writes nothing.
#[tokio::test]
async fn a_never_ending_short_code_is_kept_and_republished() {
    let alice = local_account(ALICE_WORDS, "item6-never-alice", 65).await;
    let bob = local_account(BOB_WORDS, "item6-never-bob", 66).await;
    let registry = CountRegistry::default();
    let link = join_link_text(0x77);
    let shared = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &link,
            None,
            Some(SpaceShortCodeLifetime::Never),
            NOW_MS,
        )
        .await
        .unwrap();
    let short = short_text(&shared);

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(
        codes.space_code(&shared.code, NOW_MS).unwrap(),
        Some(shared.clone())
    );

    // The republisher's pass soon after, with the records intact: this run sealed nothing yet,
    // so it seals once; the next pass reads both forms back and writes nothing.
    codes
        .republish_selected(&registry, NOW_MS + 1_000, None, 1)
        .await
        .unwrap();
    let writes = registry.writes.load(Ordering::Relaxed);
    let (report, _) = codes
        .republish_selected(&registry, NOW_MS + 2_000, None, 1)
        .await
        .unwrap();
    assert_eq!(report.published, 0);
    assert_eq!(registry.writes.load(Ordering::Relaxed), writes);

    // Months on, after the relay let everything lapse, the same short code comes back.
    for day in [20, 45, 400] {
        let at = NOW_MS + day * DAY_MS;
        registry.inner.clear();
        codes.republish(&registry, at).await.unwrap();
        assert_eq!(
            bob.app.short_codes().resolve(&registry, &short, at).await,
            Ok(ResolvedShortCode::SpaceJoin {
                link_text: link.clone()
            })
        );
        // Its ticket was sealed for a week at most: the week after, unrenewed, it is gone.
        assert!(
            bob.app
                .short_codes()
                .resolve(&registry, &short, at + 8 * DAY_MS)
                .await
                .is_err()
        );
    }
}

/// Rotating ends the old short code at once and keeps its lifetime unless a
/// new one is picked; the lookup code stays. Revoking the Space code retires
/// its short code too.
#[tokio::test]
async fn rotating_or_revoking_retires_the_short_code() {
    let alice = local_account(ALICE_WORDS, "item6-rotate-alice", 67).await;
    let bob = local_account(BOB_WORDS, "item6-rotate-bob", 68).await;
    let registry = MemoryShortCodeRegistry::default();
    let link = join_link_text(0x78);
    let codes = alice.app.short_codes();
    let shared = codes
        .create_space_code(
            &registry,
            &link,
            None,
            Some(SpaceShortCodeLifetime::Month),
            NOW_MS,
        )
        .await
        .unwrap();
    let first = short_text(&shared);

    let rotated = codes
        .rotate_space_short_code(&registry, &shared.code, None, NOW_MS + 10)
        .await
        .unwrap();
    assert_eq!(rotated.code, shared.code);
    let second = short_text(&rotated);
    assert_ne!(second, first);
    assert_eq!(rotated.short_lifetime, Some(SpaceShortCodeLifetime::Month));
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &first, NOW_MS + 20)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &second, NOW_MS + 20)
            .await,
        Ok(ResolvedShortCode::SpaceJoin {
            link_text: link.clone()
        })
    );

    // A new lifetime is a rotation too.
    let never = codes
        .rotate_space_short_code(
            &registry,
            &shared.code,
            Some(SpaceShortCodeLifetime::Never),
            NOW_MS + 30,
        )
        .await
        .unwrap();
    let third = short_text(&never);
    assert_eq!(never.short_lifetime, Some(SpaceShortCodeLifetime::Never));
    assert_eq!(never.short.as_ref().unwrap().ends_at_ms, None);
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &second, NOW_MS + 40)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    // Revoking the Space code retires both forms.
    assert!(codes.revoke_space_code(&shared.code).unwrap());
    codes.retire_pending(&registry, NOW_MS + 50).await.unwrap();
    for code in [third, shared.code.encode()] {
        assert_eq!(
            bob.app
                .short_codes()
                .resolve(&registry, &code, NOW_MS + 60)
                .await,
            Err(ShortCodeUseError::NotFound)
        );
    }
    assert_eq!(
        codes
            .rotate_space_short_code(&registry, &shared.code, None, NOW_MS + 70)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
}

/// Review minor 4: asking again for a kept code (an invite dialog opening) whose fresh tickets
/// the relays still answer writes nothing; a new ticket for it is written.
#[tokio::test]
async fn asking_again_for_a_kept_code_writes_nothing_while_it_reads_back() {
    let alice = local_account(ALICE_WORDS, "item6-ask-again-alice", 69).await;
    let registry = CountRegistry::default();
    let link = join_link_text(0x79);
    let codes = alice.app.short_codes();
    let shared = codes
        .create_space_code(&registry, &link, None, None, NOW_MS)
        .await
        .unwrap();
    let writes = registry.writes.load(Ordering::Relaxed);
    assert!(writes >= 2, "both forms were written");
    let again = codes
        .create_space_code(&registry, &link, None, None, NOW_MS + 10)
        .await
        .unwrap();
    assert_eq!(again, shared);
    assert_eq!(registry.writes.load(Ordering::Relaxed), writes);

    // The relay lost the records: they are written again.
    registry.inner.clear();
    codes
        .create_space_code(&registry, &link, None, None, NOW_MS + 20)
        .await
        .unwrap();
    assert!(registry.writes.load(Ordering::Relaxed) >= 2 * writes);
}

/// Review minor 3: reading the book (on open, and for the Space's codes) computes no short
/// code's memory-hard record root; a publish does, off the async workers.
#[tokio::test]
async fn reading_the_book_computes_no_short_code_record_root() {
    let alice = local_account(ALICE_WORDS, "item6-lazy-alice", 70).await;
    let registry = MemoryShortCodeRegistry::default();
    let shared = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x7a), None, None, NOW_MS)
        .await
        .unwrap();
    let short = short_text(&shared);
    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    hub_crypto::forget_record_root_for_test(&short);
    let before = hub_crypto::record_root_computations_for_test(&short);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(
        codes.space_codes(shared.room_id, NOW_MS).unwrap(),
        vec![shared.clone()]
    );
    assert_eq!(
        hub_crypto::record_root_computations_for_test(&short),
        before
    );

    codes.republish(&registry, NOW_MS + 1_000).await.unwrap();
    assert_eq!(
        hub_crypto::record_root_computations_for_test(&short),
        before + 1
    );
}
