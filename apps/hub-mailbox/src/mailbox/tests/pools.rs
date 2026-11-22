//! Public puzzles cannot borrow invitation/signup capacity or serialize ordinary control work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::{policy::Limits, preparation::WorkPools, protocol::Operation};
use super::fixture::*;
use hub_core::mailbox::work::{Admission, AdmissionKind, WorkOffer, WorkProof, WorkPurpose};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn work_lanes_are_isolated_and_controls_do_not_share_an_empty_lane() {
    let f = Fixture::new(40).await;
    // Two cores: one Argon2 verification at a time per purpose.
    let pools = Arc::new(WorkPools::new(Limits::for_cores(2)));
    let proof = WorkProof {
        offer: CanonicalBytes::from_value(&WorkOffer {
            purpose: WorkPurpose::REQUEST,
            entry_id: [1; 16],
            subject: [2; 32],
            body_hash: [3; 32],
            writer_endpoint: [4; 32],
            expires_at: f.clock.wall_ms + 120_000,
            bits: 0,
            nonce: [5; 16],
            signature: zero(),
            ext: Default::default(),
        })
        .unwrap(),
        solution: [6; 16],
        ext: Default::default(),
    };
    let public = Operation::Request(RequestPut {
        copy: CanonicalBytes::from_value(&f.copy(61, SizeClass::KIB_4)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::WORK,
            payload: BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    });
    let invitation = Operation::Request(RequestPut {
        copy: CanonicalBytes::from_value(&f.copy(62, SizeClass::KIB_4)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![1; 32]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    });
    let signup = Operation::Describe(Describe {
        signup: Some(
            CanonicalBytes::from_value(&SignupRequest {
                allocation: f.roster.allocation,
                recovery_key: f.roster.recovery_key,
                recovery_encryption_key: f.roster.recovery_encryption_key,
                requested_plan: None,
                work: None,
                signature: zero(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        ext: Default::default(),
    });
    let worked_signup = Operation::Describe(Describe {
        signup: Some(
            CanonicalBytes::from_value(&SignupRequest {
                allocation: f.roster.allocation,
                recovery_key: f.roster.recovery_key,
                recovery_encryption_key: f.roster.recovery_encryption_key,
                requested_plan: None,
                work: Some(CanonicalBytes::from_value(&proof).unwrap()),
                signature: zero(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        ext: Default::default(),
    });
    let control = Operation::Grants(f.grants());
    let public_guard = pools.enter(&public).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(5), pools.enter(&public))
            .await
            .is_err()
    );
    let invitation_guard =
        tokio::time::timeout(Duration::from_millis(50), pools.enter(&invitation))
            .await
            .unwrap()
            .unwrap();
    let signup_guard = tokio::time::timeout(Duration::from_millis(50), pools.enter(&signup))
        .await
        .unwrap()
        .unwrap();
    // A signup without work and an invitation take no Argon2 lane at all.
    let second_signup = tokio::time::timeout(Duration::from_millis(50), pools.enter(&signup))
        .await
        .unwrap()
        .unwrap();
    let worked_guard = tokio::time::timeout(Duration::from_millis(50), pools.enter(&worked_signup))
        .await
        .unwrap()
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(5), pools.enter(&worked_signup))
            .await
            .is_err()
    );
    let control_guard = tokio::time::timeout(Duration::from_millis(50), pools.enter(&control))
        .await
        .unwrap()
        .unwrap();
    let another_control = tokio::time::timeout(Duration::from_millis(50), pools.enter(&control))
        .await
        .unwrap()
        .unwrap();
    pools.close();
    assert!(pools.enter(&public).await.is_err());
    drop((
        public_guard,
        invitation_guard,
        signup_guard,
        second_signup,
        worked_guard,
        control_guard,
        another_control,
    ));
    tokio::time::timeout(Duration::from_millis(50), pools.drain())
        .await
        .unwrap();
    f.close().await;
}

#[tokio::test]
async fn verifications_run_in_parallel_up_to_the_cores() {
    let f = Fixture::new(41).await;
    let pools = Arc::new(WorkPools::new(Limits::for_cores(8)));
    let proof = WorkProof {
        offer: CanonicalBytes::from_value(&WorkOffer {
            purpose: WorkPurpose::REQUEST,
            entry_id: [1; 16],
            subject: [2; 32],
            body_hash: [3; 32],
            writer_endpoint: [4; 32],
            expires_at: f.clock.wall_ms + 120_000,
            bits: 0,
            nonce: [5; 16],
            signature: zero(),
            ext: Default::default(),
        })
        .unwrap(),
        solution: [6; 16],
        ext: Default::default(),
    };
    let signup = Operation::Describe(Describe {
        signup: Some(
            CanonicalBytes::from_value(&SignupRequest {
                allocation: f.roster.allocation,
                recovery_key: f.roster.recovery_key,
                recovery_encryption_key: f.roster.recovery_encryption_key,
                requested_plan: None,
                work: Some(CanonicalBytes::from_value(&proof).unwrap()),
                signature: zero(),
                ext: Default::default(),
            })
            .unwrap(),
        ),
        ext: Default::default(),
    });
    let mut guards = Vec::new();
    for _ in 0..Limits::for_cores(8).verifications {
        guards.push(
            tokio::time::timeout(Duration::from_millis(50), pools.enter(&signup))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(guards.len(), 4);
    assert!(
        tokio::time::timeout(Duration::from_millis(5), pools.enter(&signup))
            .await
            .is_err()
    );
    drop(guards);
    f.close().await;
}
