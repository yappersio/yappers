#![cfg(windows)]
use super::*;
use std::{future::Future, task::Poll, time::Duration};

async fn draft(state: &DesktopState) -> ContentResourcePolicyInput {
    let current = state.content_resource_settings().await.unwrap();
    assert!(current.free_disk_bytes > 0 && current.free_disk_bytes < (1_u64 << 53));
    ContentResourcePolicyInput {
        binding: current.binding,
        expected_revision: current.policy_revision,
        enabled: current.enabled,
        paused: current.paused,
        max_disk_bytes: 0,
        max_content_count: 0,
        max_serve_concurrency: current.max_serve_concurrency,
        max_upload_bytes_per_second: current.max_upload_bytes_per_second,
        network_condition: current.network_condition,
        battery_condition: current.battery_condition,
    }
}

#[tokio::test]
async fn resource_preview_is_readonly_and_does_not_wait_for_network() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    state
        .app
        .store()
        .physical_blobs()
        .add_owner(
            hub_store::PhysicalBlobKey::from_bytes([1; 32]),
            100,
            hub_store::PhysicalBlobOwner {
                kind: hub_store::PhysicalBlobOwnerKind::ScopedAttachmentCopy(
                    hub_core::ids::ContentId::from_bytes([1; 32]),
                ),
            },
            1,
        )
        .unwrap();
    let input = draft(&state).await;
    let revision = state.revision();
    let policy = state.app.store().content_resource_policy().get().unwrap();
    let custody = state.app.store().physical_blobs().custody().unwrap();
    let pins = state.app.store().content_pins().list().unwrap();
    let signals = state.content_resource_signals.subscribe();
    let mut invalidations = state.subscribe_state_invalidations();
    let network = state.network.lock().await;
    let preview = tokio::time::timeout(
        Duration::from_secs(2),
        state.preview_content_resource_settings(input),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!((preview.release_count, preview.release_bytes), (1, 100));
    assert_eq!(state.revision(), revision);
    assert_eq!(
        state.app.store().content_resource_policy().get().unwrap(),
        policy
    );
    assert_eq!(
        state.app.store().physical_blobs().custody().unwrap(),
        custody
    );
    assert_eq!(state.app.store().content_pins().list().unwrap(), pins);
    assert!(!signals.has_changed().unwrap());
    assert!(invalidations.try_recv().is_err());
    drop(network);
    let actual = state
        .replace_content_resource_settings(draft(&state).await)
        .await
        .unwrap();
    assert_eq!(actual.content_count, 0);
    assert_eq!(actual.policy_revision, 1);
    assert_eq!(state.revision(), revision + 1);
}

#[tokio::test]
async fn resource_preview_and_save_refuse_foreign_and_stale_bindings_before_mutation() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    for field in ["account", "device", "generation", "session", "network"] {
        for save in [false, true] {
            let mut input = draft(&state).await;
            match field {
                "account" => input.binding.account_id = "ff".repeat(32),
                "device" => input.binding.local_device_id = "ff".repeat(32),
                "generation" => input.binding.local_device_generation += 1,
                "session" => input.binding.session_id = "18446744073709551615".into(),
                _ => input.binding.network_generation = "18446744073709551615".into(),
            }
            let revision = state.revision();
            let result = if save {
                state
                    .replace_content_resource_settings(input)
                    .await
                    .map(|_| ())
            } else {
                state
                    .preview_content_resource_settings(input)
                    .await
                    .map(|_| ())
            };
            assert!(result.is_err());
            assert_eq!(state.revision(), revision);
            assert_eq!(
                state
                    .app
                    .store()
                    .content_resource_policy()
                    .get()
                    .unwrap()
                    .revision,
                0
            );
        }
    }
    let input = draft(&state).await;
    let operation = state.operations.write().await;
    let mut waiting = std::pin::pin!(state.preview_content_resource_settings(input));
    assert!(std::future::poll_fn(|cx| Poll::Ready(waiting.as_mut().poll(cx).is_pending())).await);
    state
        .network_generation_value
        .fetch_add(1, Ordering::AcqRel);
    drop(operation);
    assert!(waiting.await.is_err());
    assert_eq!(
        state
            .app
            .store()
            .content_resource_policy()
            .get()
            .unwrap()
            .revision,
        0
    );
}

#[tokio::test]
async fn resource_preview_policy_conflict_is_distinct_and_writes_no_revision_or_signal() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let input = draft(&state).await;
    state
        .app
        .store()
        .content_resource_policy()
        .replace(0, ContentResourcePolicy::default())
        .unwrap();
    let revision = state.revision();
    let signals = state.content_resource_signals.subscribe();
    assert!(matches!(
        state.preview_content_resource_settings(input).await,
        Err(DesktopStateError::ContentResourcePolicyStale)
    ));
    assert_eq!(state.revision(), revision);
    assert!(!signals.has_changed().unwrap());
    assert_eq!(
        state
            .app
            .store()
            .content_resource_policy()
            .get()
            .unwrap()
            .revision,
        1
    );
}

#[tokio::test]
async fn committed_resource_policy_reports_refresh_pending_when_binding_changes_after_enforcement()
{
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    let input = draft(&state).await;
    let before = state.revision();
    let gate = crate::state::NetworkOperationTestGate::default();
    *state.content_custody_gate.lock().unwrap() = Some(gate.clone());
    let mut pending = std::pin::pin!(state.replace_content_resource_settings(input));
    assert!(std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
    assert_eq!(
        state
            .app
            .store()
            .content_resource_policy()
            .get()
            .unwrap()
            .revision,
        1,
        "commit actually happened"
    );
    state
        .network_generation_value
        .fetch_add(1, Ordering::AcqRel);
    gate.release();
    assert!(matches!(
        pending.await,
        Err(DesktopStateError::ContentResourcePolicyRefreshPending)
    ));
    assert_eq!(
        state.revision(),
        before + 1,
        "the command error path can emit the committed revision"
    );
}

/// review R4-A-01: the preview's and the save's custody passes run without the
/// global operations lock, so another command is not queued behind them.
#[tokio::test]
async fn custody_passes_do_not_hold_the_operations_lock() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    for save in [false, true] {
        let input = draft(&state).await;
        let gate = crate::state::NetworkOperationTestGate::default();
        *state.content_custody_gate.lock().unwrap() = Some(gate.clone());
        let mut pending = std::pin::pin!(async {
            if save {
                state
                    .replace_content_resource_settings(input)
                    .await
                    .map(drop)
            } else {
                state
                    .preview_content_resource_settings(input)
                    .await
                    .map(drop)
            }
        });
        tokio::select! {
            biased;
            () = gate.wait_until_entered() => {}
            _ = pending.as_mut() => panic!("the command finished before its custody pass"),
        }
        assert!(
            state.operations.try_write().is_ok(),
            "the custody pass must not hold the operations lock"
        );
        *state.content_custody_gate.lock().unwrap() = None;
        gate.release();
        pending.await.unwrap();
    }
}
