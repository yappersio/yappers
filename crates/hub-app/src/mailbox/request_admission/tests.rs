//! The running foreground entry point consumes terminal failures and skips unchanged buffered work.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::friend_test_support::account::Account;
use hub_core::{codec::CanonicalBytes, friend::FriendDisplayName, governance::GovernanceRefs};
use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret};
use hub_store::mailbox::test_support::{Entropy, owner_service};
use std::sync::{Arc, Mutex, atomic::Ordering};
mod fixture;
use fixture::{Case, Scene};

/// A writer that keeps everything the subscriber emits.
#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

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

/// Wake finding 3: an admission line says what happened, never who the user
/// blocked or ignored, so a shared log cannot link an account prefix to it.
#[tokio::test]
async fn admission_logging_never_names_the_peer() {
    let scene = Scene::new(Case::Normal).await;
    let log = CapturedLog::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .without_time()
        .with_writer(log.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        log_admission(
            &scene.bob.app,
            scene.bob.id,
            scene.alice.id,
            &Ok(RequestAdmission::Blocked),
        );
    });
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("friend request: admission"), "{text}");
    assert!(
        text.contains("dropped") && text.contains("blocked"),
        "{text}"
    );
    let peer = format!("{}", crate::latency_trace::Short(scene.alice.id.as_bytes()));
    assert!(!text.contains(&peer), "the peer prefix leaked: {text}");
    scene.endpoint.close().await;
}

/// Whether `blocker` still holds its block of `peer` in the block index, unread through any
/// rebuild, and the block lifts only by an explicit unblock.
fn assert_block_stands_then_unblock(blocker: &Account, peer: hub_core::ids::AccountId, now: u64) {
    assert!(
        blocker
            .app
            .store()
            .account_block(blocker.id, peer)
            .unwrap()
            .is_some(),
        "the block stands"
    );
    blocker
        .app
        .friend_private_decisions()
        .unblock(&blocker.device, peer, now + 2)
        .unwrap();
    assert!(
        blocker
            .app
            .store()
            .account_block(blocker.id, peer)
            .unwrap()
            .is_none(),
        "only an explicit unblock lifts the block"
    );
}

/// Busy run 3 (Cross-machine #6): a blocked peer's friend request is dropped, never admitted
/// as a pending request, and the request-expiry sweep that follows never lifts the block.
#[tokio::test]
async fn a_blocked_peers_request_is_dropped_and_the_sweep_keeps_the_block() {
    let scene = Scene::new(Case::Normal).await;
    let now = hub_core::time::unix_now_ms_saturating();
    scene
        .bob
        .app
        .friend_private_decisions()
        .block(&scene.bob.device, scene.alice.id, now)
        .unwrap();
    assert!(matches!(scene.enter(now).await, RequestAdmission::Blocked));
    assert!(scene.event().handled);
    scene
        .bob
        .app
        .friend_private_decisions()
        .expire_unanswered_requests(&scene.bob.device, now + 1)
        .unwrap();
    assert_block_stands_then_unblock(&scene.bob, scene.alice.id, now);
    scene.endpoint.close().await;
}

/// Busy run 3 (Cross-machine #6): a request admitted before the block landed waits no more
/// once the peer is blocked, so the expiry sweep forgets the stranger's pair at once. The
/// pair going must leave the block standing: it is the owner's private policy, not the pair's.
#[tokio::test]
async fn a_request_admitted_before_the_block_expires_without_lifting_the_block() {
    let scene = Scene::new(Case::Normal).await;
    let now = hub_core::time::unix_now_ms_saturating();
    assert!(matches!(
        scene.enter(now).await,
        RequestAdmission::Published { .. }
    ));
    scene
        .bob
        .app
        .friend_private_decisions()
        .block(&scene.bob.device, scene.alice.id, now)
        .unwrap();
    assert!(
        scene
            .bob
            .app
            .store()
            .account_block(scene.bob.id, scene.alice.id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        scene
            .bob
            .app
            .friend_private_decisions()
            .expire_unanswered_requests(&scene.bob.device, now + 1)
            .unwrap(),
        1,
        "the blocked stranger's pair is forgotten"
    );
    assert_block_stands_then_unblock(&scene.bob, scene.alice.id, now);
    scene.endpoint.close().await;
}
