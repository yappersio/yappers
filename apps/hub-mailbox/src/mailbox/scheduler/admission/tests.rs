//! Namespace fairness and execution-only global/source limits.
#![allow(clippy::unwrap_used)]
use super::*;
#[test]
fn reserved_lanes_and_execution_leases_enforce_exact_limits() {
    let admission = Admission::default();
    let mut leases = Vec::new();
    for i in 0..24 {
        leases.push(
            admission
                .acquire(Source::Endpoint([i; 32]), Class::Ordinary)
                .unwrap(),
        );
    }
    assert!(
        admission
            .acquire(Source::Endpoint([90; 32]), Class::Ordinary)
            .is_err()
    );
    for i in 24..28 {
        leases.push(
            admission
                .acquire(Source::Endpoint([i; 32]), Class::Control)
                .unwrap(),
        );
    }
    for (i, class) in [
        (28, Class::Public),
        (29, Class::Public),
        (30, Class::Invitation),
        (31, Class::Signup),
    ] {
        leases.push(admission.acquire(Source::Endpoint([i; 32]), class).unwrap());
    }
    assert!(
        admission
            .acquire(Source::Endpoint([90; 32]), Class::Control)
            .is_err()
    );
    drop(leases);
    let id = AllocationId::from_bytes([1; 32]);
    let first = admission
        .acquire(Source::Endpoint([1; 32]), Class::Ordinary)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    let second = admission
        .acquire(Source::Endpoint([2; 32]), Class::Ordinary)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    assert!(
        admission
            .acquire(Source::Endpoint([3; 32]), Class::Ordinary)
            .unwrap()
            .bind(Some(id))
            .is_err()
    );
    drop(first);
    drop(second);
    assert!(
        admission
            .acquire(Source::Endpoint([3; 32]), Class::Ordinary)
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
        .acquire(Source::Endpoint([1; 32]), Class::Public)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    assert!(
        admission
            .acquire(Source::Endpoint([2; 32]), Class::Public)
            .unwrap()
            .bind(Some(id))
            .is_err()
    );
    let other = admission
        .acquire(Source::Endpoint([2; 32]), Class::Public)
        .unwrap();
    assert!(
        admission
            .acquire(Source::Endpoint([3; 32]), Class::Public)
            .is_err()
    );
    let invitation = admission
        .acquire(Source::Endpoint([4; 32]), Class::Invitation)
        .unwrap();
    let signup = admission
        .acquire(Source::Endpoint([5; 32]), Class::Signup)
        .unwrap();
    let established = admission
        .acquire(Source::Endpoint([6; 32]), Class::Ordinary)
        .unwrap()
        .bind(Some(id))
        .unwrap();
    let control = admission
        .acquire(Source::Endpoint([7; 32]), Class::Control)
        .unwrap();
    drop((public, other, invitation, signup, established, control));
    assert_eq!(admission.0.lock().unwrap().total, 0);
}
#[test]
fn a_shared_source_retains_one_established_permit_under_stranger_load() {
    let admission = Admission::default();
    let source = Source::Direct(std::net::Ipv4Addr::LOCALHOST.into());
    let public = admission.acquire(source, Class::Public).unwrap();
    let other = admission.acquire(source, Class::Public).unwrap();
    let invite = admission.acquire(source, Class::Invitation).unwrap();
    assert!(admission.acquire(source, Class::Signup).is_err());
    let established = admission.acquire(source, Class::Control).unwrap();
    assert!(admission.acquire(source, Class::Control).is_err());
    drop((public, other, invite, established));
    assert!(admission.acquire(source, Class::Signup).is_ok());
}

#[test]
fn completing_work_releases_every_counter_before_response_transport() {
    let admission = Admission::default();
    let allocation = AllocationId::from_bytes([7; 32]);
    let grant = (GrantKind::WRITE, GrantId::from_bytes([8; 16]));
    let source = Source::Endpoint([9; 32]);
    let executing = admission
        .acquire(source, Class::Ordinary)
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
        .acquire(Source::Endpoint([1; 32]), Class::Ordinary)
        .unwrap()
        .bind(Some(allocation))
        .unwrap()
        .bind_grant(Some(first))
        .unwrap();
    assert!(
        admission
            .acquire(Source::Endpoint([2; 32]), Class::Ordinary)
            .unwrap()
            .bind(Some(allocation))
            .unwrap()
            .bind_grant(Some(first))
            .is_err()
    );
    let other = admission
        .acquire(Source::Endpoint([3; 32]), Class::Ordinary)
        .unwrap()
        .bind(Some(allocation))
        .unwrap()
        .bind_grant(Some(second))
        .unwrap();
    drop((held, other));
    assert_eq!(admission.0.lock().unwrap().total, 0);
}
