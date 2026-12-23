//! Namespace fairness and execution-only global/source limits.
#![allow(clippy::unwrap_used)]
use super::*;
fn direct(marker: u8) -> Source {
    Source::of(Some(std::net::Ipv4Addr::new(198, marker, 1, 1).into()))
}
#[test]
fn reserved_lanes_and_execution_leases_enforce_exact_limits() {
    let admission = Admission::default();
    let mut leases = Vec::new();
    for i in 0..24 {
        leases.push(
            admission
                .acquire(direct(i), Class::Ordinary, false)
                .unwrap(),
        );
    }
    assert!(
        admission
            .acquire(direct(90), Class::Ordinary, false)
            .is_err()
    );
    for i in 24..28 {
        leases.push(admission.acquire(direct(i), Class::Control, false).unwrap());
    }
    for (i, class) in [
        (28, Class::Public),
        (29, Class::Public),
        (30, Class::Invitation),
        (31, Class::Signup),
    ] {
        leases.push(admission.acquire(direct(i), class, false).unwrap());
    }
    assert!(
        admission
            .acquire(direct(90), Class::Control, false)
            .is_err()
    );
    drop(leases);
    let id = AllocationId::from_bytes([1; 32]);
    let first = admission
        .acquire(direct(1), Class::Ordinary, false)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    let second = admission
        .acquire(direct(2), Class::Ordinary, false)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    let third = admission
        .acquire(direct(3), Class::Ordinary, true)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    assert!(
        admission
            .acquire(direct(4), Class::Ordinary, true)
            .unwrap()
            .bind(Some(id))
            .is_err()
    );
    drop(first);
    drop(second);
    drop(third);
    assert!(
        admission
            .acquire(direct(3), Class::Ordinary, false)
            .unwrap()
            .bind(Some(id))
            .is_ok()
    );
}
#[test]
fn public_saturation_preserves_invitation_signup_control_and_allocation_progress() {
    let admission = Admission::default();
    let id = AllocationId::from_bytes([9; 32]);
    let public = admission
        .acquire(direct(1), Class::Public, false)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    assert!(
        admission
            .acquire(direct(2), Class::Public, false)
            .unwrap()
            .bind(Some(id))
            .is_err()
    );
    let other = admission.acquire(direct(2), Class::Public, false).unwrap();
    // The public lane is sized from the cores (8 on the 4-core profile).
    let rest: Vec<_> = (2..crate::mailbox::policy::Limits::default().public)
        .map(|i| {
            admission
                .acquire(direct(100 + u8::try_from(i).unwrap()), Class::Public, false)
                .unwrap()
        })
        .collect();
    assert!(admission.acquire(direct(3), Class::Public, false).is_err());
    let invitation = admission
        .acquire(direct(4), Class::Invitation, false)
        .unwrap();
    let signup = admission.acquire(direct(5), Class::Signup, false).unwrap();
    let established = admission
        .acquire(direct(6), Class::Ordinary, false)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    let control = admission.acquire(direct(7), Class::Control, false).unwrap();
    drop((
        public,
        other,
        rest,
        invitation,
        signup,
        established,
        control,
    ));
    assert_eq!(admission.0.lock().unwrap().total, 0);
}
#[test]
fn a_shared_source_retains_one_established_permit_under_stranger_load() {
    let admission = Admission::default();
    let source = Source::of(Some(std::net::Ipv4Addr::LOCALHOST.into()));
    let public = admission.acquire(source, Class::Public, false).unwrap();
    assert!(admission.acquire(source, Class::Public, false).is_err());
    let invite = admission.acquire(source, Class::Invitation, false).unwrap();
    let signup = admission.acquire(source, Class::Signup, false).unwrap();
    let established = admission.acquire(source, Class::Control, false).unwrap();
    assert!(admission.acquire(source, Class::Control, false).is_err());
    drop((public, signup, invite, established));
    assert!(admission.acquire(source, Class::Signup, false).is_ok());
}

/// Relayed connections share one source bucket (privacy mode is relay-only),
/// so the per-source caps never apply to them: many relayed signups run at
/// once, bounded only by the core-sized class lanes, and authenticated
/// accounts still progress.
#[test]
fn relayed_strangers_run_in_parallel_without_starving_accounts() {
    let admission = Admission::default();
    let limits = crate::mailbox::policy::Limits::default();
    let signups: Vec<_> = (0..limits.signup)
        .map(|_| {
            admission
                .acquire(Source::Relayed, Class::Signup, false)
                .unwrap()
        })
        .collect();
    assert!(
        admission
            .acquire(Source::Relayed, Class::Signup, false)
            .is_err(),
        "the signup lane itself is the only bound"
    );
    let public = admission
        .acquire(Source::Relayed, Class::Public, false)
        .unwrap();
    let accounts: Vec<_> = (0..8)
        .map(|_| {
            admission
                .acquire(Source::Relayed, Class::Ordinary, true)
                .unwrap()
        })
        .collect();
    drop((signups, public, accounts));
    assert_eq!(admission.0.lock().unwrap().total, 0);
    assert!(admission.0.lock().unwrap().sources.is_empty());
}

#[test]
fn completing_work_releases_every_counter_before_response_transport() {
    let admission = Admission::default();
    let allocation = AllocationId::from_bytes([7; 32]);
    let grant = (GrantKind::WRITE, GrantId::from_bytes([8; 16]));
    let source = Source::Relayed;
    let executing = admission
        .acquire(source, Class::Ordinary, false)
        .unwrap()
        .bind(Some(allocation))
        .unwrap()
        .bind_grant(Some(grant))
        .unwrap();
    assert_eq!(admission.0.lock().unwrap().total, 1);
    drop(executing);
    let counts = admission.0.lock().unwrap();
    assert_eq!(counts.total, 0);
    assert!(counts.sources.is_empty());
    assert!(counts.allocations.is_empty());
    assert!(counts.grants.is_empty());
}

#[test]
fn one_grant_cannot_use_both_allocation_permits_before_another_grant_progresses() {
    let admission = Admission::default();
    let allocation = AllocationId::from_bytes([7; 32]);
    let first = (GrantKind::WRITE, GrantId::from_bytes([8; 16]));
    let second = (GrantKind::WRITE, GrantId::from_bytes([9; 16]));
    let held = admission
        .acquire(Source::Relayed, Class::Ordinary, false)
        .unwrap()
        .bind(Some(allocation))
        .unwrap()
        .bind_grant(Some(first))
        .unwrap();
    assert!(
        admission
            .acquire(Source::Relayed, Class::Ordinary, false)
            .unwrap()
            .bind(Some(allocation))
            .unwrap()
            .bind_grant(Some(first))
            .is_err()
    );
    let other = admission
        .acquire(Source::Relayed, Class::Ordinary, false)
        .unwrap()
        .bind(Some(allocation))
        .unwrap()
        .bind_grant(Some(second))
        .unwrap();
    drop((held, other));
    assert_eq!(admission.0.lock().unwrap().total, 0);
}

/// MS-5: requests not yet authorized never take the last of an allocation's
/// slots; the account's own authenticated session always finds it.
#[test]
fn unauthenticated_requests_leave_the_owner_a_slot() {
    let admission = Admission::default();
    let id = AllocationId::from_bytes([4; 32]);
    let held = (0..policy::MAX_ALLOCATION_UNAUTHENTICATED)
        .map(|index| {
            admission
                .acquire(
                    direct(u8::try_from(index).unwrap() + 10),
                    Class::Ordinary,
                    false,
                )
                .unwrap()
                .bind(Some(id))
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert!(
        admission
            .acquire(direct(30), Class::Ordinary, false)
            .unwrap()
            .bind(Some(id))
            .is_err(),
        "another unauthenticated request waits"
    );
    let owner = admission
        .acquire(Source::Relayed, Class::Control, true)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    drop((held, owner));
    let counts = admission.0.lock().unwrap();
    assert!(counts.allocations.is_empty());
    assert!(counts.unauthenticated.is_empty());
}

/// One relayed client cannot take every stranger lane: its unauthenticated
/// operations count against its endpoint, while other relayed clients and
/// its own authenticated session still get through.
#[test]
fn one_endpoint_holds_at_most_two_unauthenticated_operations() {
    let admission = Admission::default();
    let spammer = [7; 32];
    let held: Vec<_> = (0..crate::mailbox::policy::MAX_ENDPOINT_OPERATIONS)
        .map(|_| {
            admission
                .acquire_from(Source::Relayed, spammer, Class::Signup, false, false)
                .unwrap()
        })
        .collect();
    assert!(
        admission
            .acquire_from(Source::Relayed, spammer, Class::Public, false, false)
            .is_err()
    );
    let other = admission
        .acquire_from(Source::Relayed, [8; 32], Class::Signup, false, false)
        .unwrap();
    let session = admission
        .acquire_from(Source::Relayed, spammer, Class::Ordinary, true, false)
        .unwrap();
    drop((held, other, session));
    assert!(admission.0.lock().unwrap().endpoints.is_empty());
    assert!(
        admission
            .acquire_from(Source::Relayed, spammer, Class::Public, false, false)
            .is_ok()
    );
}

/// Decision 2026-11-29: a public mailbox rate-limits unauthenticated
/// operations per direct source, in memory only. Relayed connections and
/// signed-in sessions are never counted, and another source is unaffected.
#[test]
fn direct_sources_are_rate_limited_per_minute_only_when_unauthenticated() {
    let admission = Admission::new(policy::Limits {
        source_per_minute: 3,
        ..policy::Limits::default()
    });
    for _ in 0..3 {
        drop(
            admission
                .acquire(direct(1), Class::Ordinary, false)
                .unwrap(),
        );
    }
    assert!(matches!(
        admission.acquire(direct(1), Class::Ordinary, false),
        Err(StoreError::RetryLater)
    ));
    drop(
        admission
            .acquire(direct(2), Class::Ordinary, false)
            .unwrap(),
    );
    for _ in 0..8 {
        drop(admission.acquire(direct(1), Class::Ordinary, true).unwrap());
        drop(
            admission
                .acquire(Source::Relayed, Class::Ordinary, false)
                .unwrap(),
        );
    }
    let off = Admission::new(policy::Limits {
        source_per_minute: 0,
        ..policy::Limits::default()
    });
    for _ in 0..8 {
        drop(off.acquire(direct(1), Class::Ordinary, false).unwrap());
    }
}

/// Review: a full source map failed open (an IPv6 /64 spray then went
/// unlimited). Now new IPv6 sources share their /48 and other new sources
/// are refused, while sources already tracked keep their own budget.
#[test]
fn a_full_source_map_fails_closed_per_prefix() {
    let admission = Admission::new(policy::Limits {
        source_per_minute: 3,
        ..policy::Limits::default()
    });
    let v6 = |a: u16, b: u16| {
        Source::of(Some(
            std::net::Ipv6Addr::new(0x2001, 0xdb8, a, b, 0, 0, 0, 1).into(),
        ))
    };
    for n in 0..policy::MAX_RATE_SOURCES {
        let n = u32::try_from(n).unwrap();
        let [_, a, b, c] = n.to_be_bytes();
        let source = Source::of(Some(std::net::Ipv4Addr::new(10 + a, b, c, 1).into()));
        drop(admission.acquire(source, Class::Ordinary, false).unwrap());
    }
    let tracked = Source::of(Some(std::net::Ipv4Addr::new(10, 0, 0, 1).into()));
    drop(admission.acquire(tracked, Class::Ordinary, false).unwrap());
    let fresh_v4 = Source::of(Some(std::net::Ipv4Addr::new(203, 0, 113, 1).into()));
    assert!(matches!(
        admission.acquire(fresh_v4, Class::Ordinary, false),
        Err(StoreError::RetryLater)
    ));
    // Distinct /64s of one /48 share one budget of three.
    for subnet in 0..3 {
        drop(
            admission
                .acquire(v6(7, subnet), Class::Ordinary, false)
                .unwrap(),
        );
    }
    assert!(matches!(
        admission.acquire(v6(7, 99), Class::Ordinary, false),
        Err(StoreError::RetryLater)
    ));
    // Another /48 has its own budget.
    drop(admission.acquire(v6(8, 0), Class::Ordinary, false).unwrap());
}

/// MB-2: fresh accounts used to be able to hold every ordinary lane, locking
/// an established user out. The last quarter of the lane is reserved for
/// established allocations.
#[test]
fn the_last_quarter_of_the_ordinary_lane_is_kept_for_established_users() {
    let admission = Admission::default();
    let cap = policy::Limits::default().ordinary;
    let mut leases = Vec::new();
    for marker in 0..(cap - cap / 4) {
        let id = AllocationId::from_bytes([u8::try_from(marker).unwrap() + 1; 32]);
        leases.push(
            admission
                .acquire(Source::Relayed, Class::Ordinary, true)
                .unwrap()
                .bind_with(Some(id), false, false)
                .unwrap(),
        );
    }
    let fresh = AllocationId::from_bytes([200; 32]);
    assert!(matches!(
        admission
            .acquire(Source::Relayed, Class::Ordinary, true)
            .unwrap()
            .bind_with(Some(fresh), false, false),
        Err(StoreError::RetryLater)
    ));
    let owner = AllocationId::from_bytes([201; 32]);
    leases.push(
        admission
            .acquire(Source::Relayed, Class::Ordinary, true)
            .unwrap()
            .bind_with(Some(owner), true, false)
            .unwrap(),
    );
}

/// MBX-02 A: relayed strangers must not hold every Control lane; a signed-in user's Auth
/// or Ack still finds one.
#[test]
fn relayed_strangers_never_hold_every_control_lane() {
    let admission = Admission::default();
    let mut held = Vec::new();
    for endpoint in (0..=policy::Limits::default().control).map(|id| [0xa0 + id as u8; 32]) {
        for _ in 0..policy::MAX_ENDPOINT_OPERATIONS {
            if let Ok(lease) =
                admission.acquire_from(Source::Relayed, endpoint, Class::Control, false, false)
            {
                held.push(lease);
            }
        }
    }
    assert!(
        admission
            .acquire_from(direct(7), [0x07; 32], Class::Control, true, false)
            .is_ok(),
        "a signed-in user's Ack is refused while {} stranger frames hold the lanes",
        held.len()
    );
}

/// MBX-02 B: unsigned frames that merely name a victim must not refuse its friends.
#[test]
fn unsigned_frames_naming_a_victim_never_refuse_its_friends() {
    let admission = Admission::default();
    let victim = AllocationId::from_bytes([9; 32]);
    let mut held = Vec::new();
    for endpoint in [[0xa1; 32], [0xa2; 32]] {
        for _ in 0..policy::MAX_ENDPOINT_OPERATIONS {
            if let Ok(lease) =
                admission.acquire_from(Source::Relayed, endpoint, Class::Control, false, false)
                && let Ok(lease) = lease.bind_with(Some(victim), false, true)
            {
                held.push(lease);
            }
        }
    }
    // A friend on another mailbox delivers with its grant signature, not a session.
    assert!(
        admission
            .acquire_from(direct(3), [0x03; 32], Class::Ordinary, false, false)
            .unwrap()
            .bind_with(Some(victim), false, false)
            .is_ok(),
        "{} unsigned frames naming the victim refuse its friends",
        held.len()
    );
}

/// MBX-02: a claimed binding never lends the named allocation's places, and an unsigned
/// plain sign-in (a read) is charged to no allocation at all.
#[test]
fn claimed_bindings_are_counted_apart_and_released() {
    // Enough Control lanes that only the per-allocation claimed bound can refuse.
    let admission = Admission::new(policy::Limits::for_cores(16));
    let victim = AllocationId::from_bytes([9; 32]);
    let claimed = |endpoint: u8, read: bool| {
        admission
            .acquire_from(Source::Relayed, [endpoint; 32], Class::Control, false, read)
            .and_then(|lease| lease.bind_with(Some(victim), false, true))
    };
    let first = claimed(1, false).unwrap();
    let second = claimed(2, true).unwrap();
    let third = claimed(3, false).unwrap();
    assert!(
        claimed(4, false).is_err(),
        "at most MAX_ALLOCATION_CLAIMED claimed mutations per allocation"
    );
    // The victim's own session still has all of its places.
    let own: Vec<_> = (0..policy::MAX_ALLOCATION_OPERATIONS)
        .map(|_| {
            admission
                .acquire_from(Source::Relayed, [0x55; 32], Class::Ordinary, true, true)
                .unwrap()
                .bind_with(Some(victim), true, false)
                .unwrap()
        })
        .collect();
    drop((first, second, third, own));
    let counts = admission.0.lock().unwrap();
    assert!(counts.claimed.is_empty());
    assert!(counts.allocations.is_empty());
    assert_eq!(counts.unauthenticated_control, 0);
}

/// Carrier-grade NAT: the IPv4 addresses of one /24 used to share one source's places, so a
/// few users behind one carrier block refused each other. Each address now holds its own
/// share, and the /24 together a looser ceiling.
#[test]
fn ipv4_addresses_of_one_block_each_hold_their_own_places_under_a_looser_ceiling() {
    let admission = Admission::default();
    let host = |last: u8| Source::host(Some(std::net::Ipv4Addr::new(100, 64, 0, last).into()));
    let mut held = Vec::new();
    for _ in 0..policy::MAX_SOURCE_OPERATIONS {
        held.push(admission.acquire(host(1), Class::Ordinary, false).unwrap());
    }
    assert!(admission.acquire(host(1), Class::Ordinary, false).is_err());
    assert!(
        admission.acquire(host(2), Class::Ordinary, false).is_ok(),
        "a neighbour behind the same /24 still gets a place"
    );
    // One stranger operation per address and class, several per /24.
    let public = admission.acquire(host(3), Class::Public, false).unwrap();
    assert!(admission.acquire(host(3), Class::Public, false).is_err());
    let other = admission.acquire(host(4), Class::Public, false).unwrap();
    drop((public, other));
    // The /24 together: BLOCK_SOURCES addresses' worth of places.
    for last in 2..=u8::try_from(policy::BLOCK_SOURCES).unwrap() {
        for _ in 0..policy::MAX_SOURCE_OPERATIONS {
            if let Ok(lease) = admission.acquire(host(last), Class::Ordinary, false) {
                held.push(lease);
            }
        }
    }
    assert_eq!(
        held.len(),
        policy::MAX_SOURCE_OPERATIONS * policy::BLOCK_SOURCES
    );
    assert!(
        admission
            .acquire(host(200), Class::Ordinary, false)
            .is_err(),
        "the /24 ceiling holds"
    );
    let elsewhere = Source::host(Some(std::net::Ipv4Addr::new(100, 64, 1, 1).into()));
    assert!(admission.acquire(elsewhere, Class::Ordinary, false).is_ok());
    drop(held);
    let counts = admission.0.lock().unwrap();
    assert!(counts.sources.is_empty());
    assert!(counts.stranger_classes.is_empty());
}

/// Unsigned sign-in reads leave room for a signed-in session's acknowledgements.
#[test]
fn sign_in_reads_never_hold_every_control_lane() {
    let admission = Admission::default();
    let control = policy::Limits::default().control;
    let mut held = Vec::new();
    for endpoint in (0..2 * control).map(|id| [id as u8 + 1; 32]) {
        if let Ok(lease) =
            admission.acquire_from(Source::Relayed, endpoint, Class::Control, false, true)
        {
            held.push(lease);
        }
    }
    assert_eq!(held.len(), control - control / 4);
    let signed_in = admission
        .acquire_from(Source::Relayed, [0xfe; 32], Class::Control, true, false)
        .unwrap();
    drop((held, signed_in));
    assert_eq!(admission.0.lock().unwrap().unproven_control, 0);
}
