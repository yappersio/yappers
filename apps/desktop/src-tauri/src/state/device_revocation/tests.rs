#![cfg(windows)]
use super::*;
use crate::state::{NetworkCondition, NetworkStatus, StartupAccount};
use hub_core::governance::GovernanceRefs;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use std::{future::Future, sync::atomic::Ordering, task::Poll};
const SEED: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

fn admit(into: &DesktopState, operations: &[hub_core::governance::RootGovernanceEnvelope]) {
    let account = into
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let complete = validate_complete_governance(account, operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, operations).unwrap();
    into.app
        .store()
        .merge_governance_with_manifest(
            operations,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
}
async fn revoked_on_sibling() -> (tempfile::TempDir, DesktopState, NetworkOperationContext) {
    revoked_on_sibling_with(None).await
}
async fn revoked_on_sibling_with(
    network: Option<crate::network::DesktopNetworkConfig>,
) -> (tempfile::TempDir, DesktopState, NetworkOperationContext) {
    let directory = tempfile::tempdir().unwrap();
    let sibling_directory = tempfile::tempdir().unwrap();
    let local = DesktopState::open_with_network(Some(directory.path()), network).unwrap();
    let sibling = DesktopState::open(Some(sibling_directory.path())).unwrap();
    local
        .create_seeded_account_fixture(SEED.into())
        .await
        .unwrap();
    sibling
        .create_seeded_account_fixture(SEED.into())
        .await
        .unwrap();
    let context = local
        .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
        .await
        .unwrap();
    let sibling_identity = sibling.app.store().local_identity().unwrap().unwrap();
    assert_eq!(context.identity.account_id(), sibling_identity.account_id());
    assert_ne!(context.identity.device_id(), sibling_identity.device_id());
    let mut operations = local
        .app
        .store()
        .governance()
        .load_page(context.identity.account_id(), None, 512)
        .unwrap()
        .operations;
    for op in sibling
        .app
        .store()
        .governance()
        .load_page(context.identity.account_id(), None, 512)
        .unwrap()
        .operations
    {
        if !operations
            .iter()
            .any(|old| old.unsigned.governance_op_id == op.unsigned.governance_op_id)
        {
            operations.push(op);
        }
    }
    admit(&local, &operations);
    admit(&sibling, &operations);
    let complete =
        validate_complete_governance(context.identity.account_id(), &operations).unwrap();
    let root = sibling.app.unlock_local_root_windows().unwrap();
    let revoked = root
        .root()
        .revoke_device(
            context.identity.device_id(),
            context.identity.device_generation(),
            0,
            None,
            GovernanceRefs::new(complete.reduction().governance_heads.clone()).unwrap(),
            complete
                .reduction()
                .accepted
                .iter()
                .map(|node| node.logical_height)
                .max()
                .unwrap_or(0)
                + 1,
        )
        .unwrap();
    root.lock();
    operations.push(revoked);
    admit(&sibling, &operations);
    admit(&local, &operations);
    (directory, local, context)
}

#[tokio::test]
async fn sibling_root_signed_revoke_is_fresh_exact_local_status_and_one_notice_without_losing_account()
 {
    let (_directory, state, context) = revoked_on_sibling().await;
    let revision = state.revision();
    let mut events = state.subscribe_device_revocation();
    let checkpoint = state
        .app
        .store()
        .account_views()
        .load_current_checkpoint(context.identity.account_id())
        .unwrap();
    // The loader intentionally returns None when governance has made the
    // materialized view stale. A successful activation/rebuild would make
    // it current (Some). Status must still prove the fresh revoke without
    // rebuilding that projection; this does not assert raw stored bytes.
    assert!(
        checkpoint.is_none(),
        "the newly admitted governance has no current materialized view"
    );
    let status = state.current_device_revocation().await.unwrap();
    assert!(status.revoked);
    assert_eq!(status.reason, Some("device_revoked"));
    assert_eq!(
        state.revision(),
        revision,
        "readonly status emits no revision"
    );
    assert!(events.try_recv().is_err());
    assert_eq!(
        state
            .app
            .store()
            .account_views()
            .load_current_checkpoint(context.identity.account_id())
            .unwrap(),
        checkpoint,
        "the fresh revoke projection must not activate/rebuild an account view"
    );
    assert!(
        state
            .refresh_network_after_invalidation(context.identity.account_id())
            .await
            .is_some()
    );
    assert_eq!(events.try_recv().unwrap(), status);
    assert!(
        matches!(state.ready_account().unwrap(),StartupAccount::Ready(identity) if identity==context.identity)
    );
    assert_eq!(
        state.network_diagnostic_condition().1,
        Some("device_revoked")
    );
    let revision = state.revision();
    assert_eq!(
        state
            .refresh_network_after_invalidation(context.identity.account_id())
            .await,
        None
    );
    assert_eq!(state.revision(), revision);
    assert!(events.try_recv().is_err());
    assert!(state.current_device_revocation().await.unwrap().revoked);
}

#[tokio::test]
async fn revoked_status_never_substitutes_other_generation_or_conflict_inactive_unknown() {
    let (_directory, state, context) = revoked_on_sibling().await;
    let devices = state.app.devices().list_readonly().unwrap();
    assert!(exact_revoked(&devices, context));
    for status in [
        hub_app::DeviceAuthorityStatus::Active,
        hub_app::DeviceAuthorityStatus::Conflict,
        hub_app::DeviceAuthorityStatus::Inactive,
    ] {
        let mut changed = devices.clone();
        for d in &mut changed.devices {
            if d.is_local {
                d.status = status;
            }
        }
        assert!(!exact_revoked(&changed, context));
    }
    let mut changed = devices.clone();
    for d in &mut changed.devices {
        if d.is_local {
            d.device_generation += 1;
        }
    }
    assert!(!exact_revoked(&changed, context));
    let mut changed = devices.clone();
    for d in &mut changed.devices {
        if d.is_local {
            d.is_local = false;
        }
    }
    assert!(!exact_revoked(&changed, context));
    let mut changed = devices.clone();
    changed.devices.retain(|d| !d.is_local);
    assert!(!exact_revoked(&changed, context));
}

#[tokio::test]
async fn delayed_revoked_network_retirement_does_not_publish_into_new_generation() {
    let (_directory, state, context) = revoked_on_sibling().await;
    let mut events = state.subscribe_device_revocation();
    let network = state.network.lock().await;
    let mut pending =
        std::pin::pin!(state.refresh_network_after_invalidation(context.identity.account_id()));
    assert!(std::future::poll_fn(|cx| Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
    state
        .network_generation_value
        .fetch_add(1, Ordering::AcqRel);
    drop(network);
    assert!(pending.await.is_none());
    assert!(events.try_recv().is_err());
    assert!(state.device_revocation_at(context).is_err());
}

#[tokio::test]
async fn recovering_and_recovery_required_invalidations_keep_the_existing_refresh_path() {
    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state
        .create_seeded_account_fixture(SEED.into())
        .await
        .unwrap();
    let identity = state.app.store().local_identity().unwrap().unwrap();
    for account in [
        StartupAccount::Recovering(identity),
        StartupAccount::RecoveryRequired(Some(identity)),
    ] {
        *state.account.lock().unwrap() = account;
        *state.network_condition.lock().unwrap() = NetworkCondition::healthy(NetworkStatus::Ready);
        let before = state.revision();
        assert!(
            state
                .refresh_network_after_invalidation(identity.account_id())
                .await
                .is_some()
        );
        assert!(state.revision() > before);
        assert_eq!(
            state.network_condition().status,
            NetworkStatus::Unconfigured
        );
    }
}

/// R2-04: the one-shot shutdown is not undone by a lazy start (the join preview, the scoped and
/// short-code commands) or by the app's own network start.
#[tokio::test]
async fn a_revoked_device_never_starts_its_network_again_lazily_or_at_startup() {
    use hub_mailbox::{MailboxService, MailboxServiceConfig};
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            hub_net::EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let config = crate::network::DesktopNetworkConfig::local(route);
    let (_directory, state, context) = revoked_on_sibling_with(Some(config)).await;
    state.initialize_content_storage().await.unwrap();
    assert!(
        state
            .refresh_network_after_invalidation(context.identity.account_id())
            .await
            .is_some()
    );
    assert_eq!(
        state.network_diagnostic_condition().1,
        Some("device_revoked")
    );
    {
        let mut network = state.network.lock().await;
        assert!(
            network
                .ensure_running(std::sync::Arc::clone(&state.app))
                .await
                .is_err()
        );
        assert!(!network.is_running());
    }
    state.start_network().await;
    assert!(!state.network.lock().await.is_running());
    assert_eq!(
        state.network_diagnostic_condition().1,
        Some("device_revoked")
    );
    state.shutdown_network().await;
    mailbox.shutdown().await.unwrap();
}
