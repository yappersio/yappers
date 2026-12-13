//! A shown code must remain readable while its replicas hold different publications.
use super::*;
use hub_net::short_code_registry::{
    PkarrShortCodeRegistry, RESOLVE_GRACE,
    test_support::{Health, SimulatedRelay},
};

#[tokio::test(start_paused = true)]
async fn a_shown_code_resolves_without_mixing_two_complete_replica_publications() {
    let alice = local_account(ALICE_WORDS, "replica-alice", 23).await;
    let bob = local_account(BOB_WORDS, "replica-bob", 37).await;
    let old = SimulatedRelay::new(Health::Up);
    let new = SimulatedRelay::new(Health::Up);
    name_profile(&alice, "Before");
    let code = alice
        .app
        .short_codes()
        .friend_code(
            &PkarrShortCodeRegistry::over_simulated(&[&old]),
            &alice.published_invite(),
            NOW_MS,
        )
        .await
        .unwrap();
    assert!(old.holds(&today_keys(&code).record_seed(1)).is_some());
    name_profile(&alice, "After");
    let refreshed = alice
        .app
        .short_codes()
        .friend_code(
            &PkarrShortCodeRegistry::over_simulated(&[&new]),
            &alice.published_invite(),
            NOW_MS,
        )
        .await
        .unwrap();
    assert_eq!(refreshed, code);
    assert!(
        new.holds(&today_keys(&code).record_seed(0))
            .unwrap()
            .more_recent_than(&old.holds(&today_keys(&code).record_seed(0)).unwrap())
    );
    new.delay_read(&today_keys(&code).record_seed(1), RESOLVE_GRACE * 2);
    for relay in [&old, &new] {
        assert!(
            bob.app
                .short_codes()
                .resolve(
                    &PkarrShortCodeRegistry::over_simulated(&[relay]),
                    &code.display(),
                    NOW_MS,
                )
                .await
                .is_ok()
        );
    }
    let registry = PkarrShortCodeRegistry::over_simulated(&[&old, &new]);
    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await;
    assert!(
        resolved.is_ok(),
        "lookup failed: {:?}",
        resolved.as_ref().err()
    );
    assert!(
        matches!(resolved, Ok(ResolvedShortCode::FriendInvite { invite, display_name: Some(label), .. })
        if invite.discovery().unwrap().account_id == alice.account_id && label == "After")
    );
    let deadline = hub_net::short_code_registry::SHORT_CODE_REGISTRY_TIMEOUT;
    new.delay_read(&today_keys(&code).record_seed(1), deadline * 2);
    let started = tokio::time::Instant::now();
    assert!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), NOW_MS)
            .await
            .is_ok()
    );
    assert_eq!(started.elapsed(), deadline);
    new.delay_read(&today_keys(&code).record_seed(1), std::time::Duration::ZERO);
    assert!(
        matches!(bob.app.short_codes().resolve(&registry, &code.display(), NOW_MS).await,
        Ok(ResolvedShortCode::FriendInvite { display_name: Some(label), .. }) if label == "After")
    );
    // The record days owed after today's, as the republisher writes them (REL-19).
    assert!(alice.app.short_code_state().owed.publish(&registry).await);
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &code.display(), NOW_MS + DAY_MS)
            .await,
        Err(ShortCodeUseError::Expired)
    );

    let left = SimulatedRelay::new(Health::Up);
    let right = SimulatedRelay::new(Health::Up);
    for index in 0..SHORT_CODE_MAX_CHUNKS {
        if let Some(packet) = new.holds(&today_keys(&code).record_seed(index as u8)) {
            if index.is_multiple_of(2) {
                left.store(&packet);
            } else {
                right.store(&packet);
            }
        }
    }
    let split = PkarrShortCodeRegistry::over_simulated(&[&left, &right]);
    assert!(
        bob.app
            .short_codes()
            .resolve(&split, &code.display(), NOW_MS)
            .await
            .is_ok()
    );
}
