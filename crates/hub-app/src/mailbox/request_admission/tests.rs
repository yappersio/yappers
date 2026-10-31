//! The running foreground entry point consumes terminal failures and skips unchanged buffered work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
#[path = "../../../tests/support/current_account.rs"]
mod account;
use account::Account;
use hub_core::{codec::CanonicalBytes, friend::FriendDisplayName, governance::GovernanceRefs};
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret};
use hub_store::mailbox::test_support::{Entropy, owner_service};
use std::sync::atomic::Ordering;
mod fixture;
use fixture::{Case, Scene};

#[tokio::test]
async fn one_hundred_unchanged_foreground_turns_do_not_repeat_buffered_admission() {
    let scene = Scene::new(Case::MissingAnchor).await;
    assert!(matches!(
        scene.enter(hub_core::time::unix_now_ms_saturating()).await,
        RequestAdmission::Deferred
    ));
    assert_eq!(
        scene
            .bob
            .app
            .request_admission_preparations
            .load(Ordering::Relaxed),
        1
    );
    for _ in 0..100 {
        scene.foreground().await;
    }
    assert_eq!(
        scene
            .bob
            .app
            .request_admission_preparations
            .load(Ordering::Relaxed),
        1
    );
    assert!(!scene.event().handled);
    assert!(scene.event().ext.deferred_inputs.is_some());
    assert_eq!(scene.bob.state(scene.alice.id), None);
    scene.endpoint.close().await;
}

#[tokio::test]
async fn expired_and_unauthorized_requests_finish_once_without_document_effects() {
    for case in [Case::Normal, Case::WrongAuthorization] {
        let scene = Scene::new(case).await;
        let now = if matches!(case, Case::Normal) {
            scene.event().not_after
        } else {
            hub_core::time::unix_now_ms_saturating()
        };
        assert!(matches!(scene.enter(now).await, RequestAdmission::Rejected));
        let finished = scene.event();
        assert!(finished.handled && finished.ext.rejected == Some(true));
        let before = scene
            .bob
            .app
            .request_admission_preparations
            .load(Ordering::Relaxed);
        for _ in 0..3 {
            scene.foreground().await;
        }
        assert_eq!(
            scene
                .bob
                .app
                .request_admission_preparations
                .load(Ordering::Relaxed),
            before
        );
        assert_eq!(scene.bob.state(scene.alice.id), None);
        scene.endpoint.close().await;
    }
}

#[tokio::test]
async fn an_author_frozen_after_verification_is_consumed_under_the_latest_union() {
    let scene = Scene::new(Case::Normal).await;
    let root = scene.alice.mnemonic.derive_root_signing_key().unwrap();
    let mut operations = scene.alice.operations.clone();
    operations.push(
        root.revoke_device(
            scene.alice.device.device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(vec![operations[0].unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap(),
    );
    let latest =
        hub_viewbase::ValidatedMailboxAuthority::validate(scene.alice.id, operations).unwrap();
    let prepared = scene
        .bob
        .app
        .store()
        .mailbox()
        .prepare_control_authority(scene.bob.id, latest)
        .unwrap();
    scene
        .bob
        .app
        .store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    assert!(matches!(
        scene.enter(hub_core::time::unix_now_ms_saturating()).await,
        RequestAdmission::Rejected
    ));
    assert!(scene.event().handled && scene.event().ext.rejected == Some(true));
    scene.foreground().await;
    assert_eq!(
        scene
            .bob
            .app
            .request_admission_preparations
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(scene.bob.state(scene.alice.id), None);
    scene.endpoint.close().await;
}

#[tokio::test]
async fn unknown_request_semantics_are_handled_once_with_the_exact_opaque_body_retained() {
    let scene = Scene::new(Case::Normal).await;
    hub_store::mailbox::test_support::retain_unknown_request_body(
        scene.bob.app.store(),
        scene.event(),
    )
    .unwrap();
    let body = scene.event().body;
    assert!(matches!(
        scene.enter(hub_core::time::unix_now_ms_saturating()).await,
        RequestAdmission::Rejected
    ));
    assert!(scene.event().handled && scene.event().ext.rejected == Some(true));
    scene.foreground().await;
    assert_eq!(scene.event().body, body);
    assert_eq!(
        scene
            .bob
            .app
            .request_admission_preparations
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(scene.bob.state(scene.alice.id), None);
    scene.endpoint.close().await;
}
