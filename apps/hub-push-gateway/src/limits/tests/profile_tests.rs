use super::*;

#[test]
fn a_spent_profile_cannot_be_replaced_and_a_full_table_evicts_the_nearest_refill() {
    let mut limiter = Limiter::new(2);
    let now = Instant::now();
    let message = [
        Rate::spaced(Duration::from_secs(3)),
        Rate::per(120, Duration::from_secs(3600)),
    ];
    let call = [
        Rate::spaced(Duration::from_secs(2)),
        Rate::per(30, Duration::from_secs(3600)),
    ];
    limiter.take(1, &message, 1.0, now).unwrap();
    limiter
        .take(2, &message, 1.0, now + Duration::from_secs(1))
        .unwrap();
    let later = now + Duration::from_secs(2);
    assert!(limiter.take(1, &message, 1.0, later).is_err());
    assert!(
        limiter.take(1, &call, 1.0, later).is_err(),
        "profile cannot be replaced"
    );
    assert!(limiter.take(3, &call, 1.0, later).is_ok(), "never refused");
    assert!(!limiter.contains_key(&1), "key 1 was nearest to refilled");
    assert_eq!(limiter.buckets.len(), 2);
    assert_eq!(limiter.expiry.len(), 2);
}
#[test]
fn due_cleanup_is_bounded_and_repeated_takes_never_grow_stale_expiry_entries() {
    let mut limiter = Limiter::new(4096);
    let now = Instant::now();
    let rates = [Rate::spaced(Duration::from_secs(1))];
    for key in 0..4096 {
        limiter.take(key, &rates, 1.0, now).unwrap();
    }
    let later = now + Duration::from_secs(2);
    limiter.take(5000, &rates, 1.0, later).unwrap();
    assert_eq!(limiter.buckets.len(), 4096 - CLEANUP_TURN + 1);
    for _ in 0..10_000 {
        assert!(limiter.take(5000, &rates, 1.0, later).is_err());
        assert_eq!(limiter.expiry.len(), limiter.buckets.len());
    }
    assert_eq!(limiter.buckets.len(), 1);
}
