use super::*;
use crate::state::StartupAccount;
use std::{future::Future, sync::atomic::Ordering, task::Poll};

async fn context(state: &DesktopState) -> NetworkOperationContext {
    state
        .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
        .await
        .unwrap()
}

fn preview() -> ScopedJoinPreview {
    ScopedJoinPreview {
        link: None,
        status: ScopedJoinPreviewStatus::Invalid,
    }
}

#[tokio::test]
async fn preview_waiting_for_network_refuses_stale_generation_before_runtime_use() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let captured = context(&state).await;
    let network = state.network.lock().await;
    let mut pending = std::pin::pin!(state.read_join_preview(
        captured,
        "malformed",
        hub_app::ScopedPreviewDial::Unasked
    ));
    assert!(std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
    let _operation = state.operations.write().await;
    state.begin_network_generation();
    drop(_operation);
    drop(network);
    assert!(matches!(
        pending.await,
        Err(DesktopStateError::FriendNetworkUnavailable)
    ));
    // A fresh request on the same offline account still gets its typed verdict.
    assert_eq!(
        state
            .scoped_preview_join("malformed".into(), hub_app::ScopedPreviewDial::Unasked)
            .await
            .unwrap()
            .status,
        "invalid"
    );
}

#[tokio::test]
async fn preview_publication_rechecks_generation_after_wait_and_allows_fresh_result() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let captured = context(&state).await;
    let operation = state.operations.write().await;
    let mut pending = std::pin::pin!(state.publish_join_preview(captured, preview()));
    assert!(std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
    state.begin_network_generation();
    drop(operation);
    assert!(matches!(
        pending.await,
        Err(DesktopStateError::FriendNetworkUnavailable)
    ));
    assert_eq!(
        state
            .publish_join_preview(context(&state).await, preview())
            .await
            .unwrap()
            .status,
        ScopedJoinPreviewStatus::Invalid
    );
}

#[tokio::test]
async fn preview_rejects_shutdown_session_and_account_changes_instead_of_publishing() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let captured = context(&state).await;
    let mut foreign_session = captured;
    foreign_session.session_id = captured.session_id.wrapping_add(1);
    assert!(
        state
            .publish_join_preview(foreign_session, preview())
            .await
            .is_err()
    );
    state.shutting_down.store(true, Ordering::Release);
    assert!(
        state
            .publish_join_preview(captured, preview())
            .await
            .is_err()
    );
    state.shutting_down.store(false, Ordering::Release);
    let other_directory = tempfile::tempdir().unwrap();
    let other = DesktopState::open(Some(other_directory.path())).unwrap();
    other.create_account().await.unwrap();
    *state.account.lock().unwrap() = other.ready_account().unwrap();
    assert!(
        state
            .publish_join_preview(captured, preview())
            .await
            .is_err()
    );
    // Even a newly captured in-memory identity must match the actual store.
    let mismatched = context(&state).await;
    assert!(matches!(
        state.publish_join_preview(mismatched, preview()).await,
        Err(DesktopStateError::DeviceProjection)
    ));
    *state.account.lock().unwrap() = StartupAccount::Ready(captured.identity);
    assert!(
        state
            .publish_join_preview(captured, preview())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn preview_rechecks_a_real_stored_local_device_revoke_after_publication_wait() {
    use hub_core::governance::GovernanceRefs;
    use hub_viewbase::{ManifestCatalog, validate_complete_governance};

    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let captured = context(&state).await;
    assert!(state.ensure_join_preview_current(captured).is_ok());
    let operation = state.operations.write().await;
    let mut pending = std::pin::pin!(state.publish_join_preview(captured, preview()));
    assert!(std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
    let current = state
        .app
        .store()
        .governance()
        .load_page(captured.identity.account_id(), None, 512)
        .unwrap();
    let root = state.app.unlock_local_root_windows().unwrap();
    let sibling = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let authorized = root
        .root()
        .authorize_device(
            &sibling,
            hub_core::ids::IrohEndpointId::from_bytes([0xad; 32]),
            GovernanceRefs::new(current.frontier.clone()).unwrap(),
            1,
        )
        .unwrap();
    let revoked = root
        .root()
        .revoke_device(
            captured.identity.device_id(),
            captured.identity.device_generation(),
            0,
            None,
            GovernanceRefs::new(vec![authorized.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    root.lock();
    let mut operations = current.operations;
    operations.push(authorized);
    operations.push(revoked.clone());
    let complete =
        validate_complete_governance(captured.identity.account_id(), &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    state
        .app
        .store()
        .merge_governance_with_manifest(
            &operations,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    assert!(
        state.network_operation_is_current(captured),
        "in-memory owner did not change"
    );
    drop(operation);
    assert!(matches!(
        pending.await,
        Err(DesktopStateError::DeviceProjection)
    ));
}

#[tokio::test]
async fn oversized_preview_stays_local_and_refuses_nonready_account() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    let oversized = "x".repeat(MAX_PREVIEW_INPUT_BYTES + 1);
    assert!(
        state
            .scoped_preview_join(oversized.clone(), hub_app::ScopedPreviewDial::Unasked)
            .await
            .is_err()
    );
    state.create_account().await.unwrap();
    let _network = state.network.lock().await;
    assert_eq!(
        state
            .scoped_preview_join(oversized, hub_app::ScopedPreviewDial::Unasked)
            .await
            .unwrap()
            .status,
        "invalid"
    );
}
