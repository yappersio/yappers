//! Native projection and cancellation of the App-owned restore driver.
//! The journal attempt counter changes with progress; this owner binding does not.
use super::*;
use hub_app::{AccountRestorePhase, AccountRestoreRuntime, AccountRestoreStatus};
use hub_core::ids::{DeviceId, IrohEndpointId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RestoreOwnerBinding {
    legacy: bool,
    session_id: u64,
    network_generation: u64,
    owner_generation: u64,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    endpoint_id: IrohEndpointId,
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use hub_mailbox::{MailboxService, MailboxServiceConfig};
    use hub_net::EndpointMode;
    use tokio::time::{Duration, timeout};
    const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    #[tokio::test]
    async fn native_restore_owner_is_visible_and_shutdown_joins_without_ready() {
        timeout(Duration::from_secs(30), async {
            let mailbox_dir = tempfile::tempdir().unwrap();
            let mailbox = MailboxService::start(
                MailboxServiceConfig::load_or_create(
                    Some(mailbox_dir.path()),
                    EndpointMode::LocalOnly,
                )
                .unwrap(),
            )
            .await
            .unwrap();
            let route =
                hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
            let account_dir = tempfile::tempdir().unwrap();
            let state = Arc::new(
                DesktopState::open_with_network(
                    Some(account_dir.path()),
                    Some(DesktopNetworkConfig::local(route)),
                )
                .unwrap(),
            );
            state.import_account(SEED.to_owned()).await.unwrap();
            let mut progress = state.subscribe_restore_progress();
            let starting = {
                let state = Arc::clone(&state);
                tokio::spawn(async move { state.start_network().await })
            };
            loop {
                progress.changed().await.unwrap();
                if let AccountSnapshot::RecoveryRequired {
                    restore_status: Some(status),
                    ..
                } = state.snapshot().unwrap().account
                    && status.retrying
                {
                    break;
                }
            }
            assert!(state.app.store().local_identity().unwrap().is_none());
            assert!(state.restore_owner.lock().unwrap().is_some());
            assert!(!state.network.lock().await.is_running());
            assert!(state.shutdown_network().await.is_clean());
            starting.await.unwrap();
            assert!(state.restore_owner.lock().unwrap().is_none());
            assert!(matches!(
                *state.account.lock().unwrap(),
                StartupAccount::Restoring(_)
            ));
            assert!(state.app.store().local_identity().unwrap().is_none());
            assert!(
                !state
                    .app
                    .account_restore_status()
                    .unwrap()
                    .unwrap()
                    .retrying
            );
            mailbox.shutdown().await.unwrap();
        })
        .await
        .expect("native restore shutdown must join its owned driver");
    }

    #[tokio::test]
    async fn stale_ready_watch_never_hands_off_or_publishes_progress() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.import_account(SEED.to_owned()).await.unwrap();
        let mut status = state.app.account_restore_status().unwrap().unwrap();
        let binding = RestoreOwnerBinding {
            legacy: false,
            session_id: state.session_id,
            network_generation: state.network_generation_value.load(Ordering::Acquire),
            owner_generation: 1,
            account_id: status.account_id,
            device_id: status.device_id,
            device_generation: status.device_generation,
            endpoint_id: status.endpoint_id,
        };
        *state.restore_owner.lock().unwrap() = Some(RestoreOwnerSnapshot { binding });
        state.begin_network_generation();
        status.phase = AccountRestorePhase::Ready;
        let before = state.revision();
        assert!(!state.apply_restore_progress(binding, &status).await);
        assert!(!state.finish_account_restore(binding, &status).await);
        assert_eq!(state.revision(), before);
        assert!(state.app.store().local_identity().unwrap().is_none());
        assert!(matches!(
            *state.account.lock().unwrap(),
            StartupAccount::Restoring(_)
        ));
    }

    #[tokio::test]
    async fn locking_pending_restore_cancels_live_owner_and_keeps_journal() {
        timeout(Duration::from_secs(30), async {
            let mailbox_dir = tempfile::tempdir().unwrap();
            let mailbox = MailboxService::start(
                MailboxServiceConfig::load_or_create(
                    Some(mailbox_dir.path()),
                    EndpointMode::LocalOnly,
                )
                .unwrap(),
            )
            .await
            .unwrap();
            let route =
                hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
            let account_dir = tempfile::tempdir().unwrap();
            let state = Arc::new(
                DesktopState::open_with_network(
                    Some(account_dir.path()),
                    Some(DesktopNetworkConfig::local(route)),
                )
                .unwrap(),
            );
            state
                .import_account_with_password(SEED.to_owned(), Some("restore password".to_owned()))
                .await
                .unwrap();
            // Exact pending credentials are opened by the existing password path.
            if state.app_password_keys_sealed() {
                state
                    .app_unlock("restore password".to_owned())
                    .await
                    .unwrap();
            }
            let mut progress = state.subscribe_restore_progress();
            let starting = {
                let state = Arc::clone(&state);
                tokio::spawn(async move { state.start_network().await })
            };
            loop {
                progress.changed().await.unwrap();
                if let AccountSnapshot::RecoveryRequired {
                    restore_status: Some(status),
                    ..
                } = state.snapshot().unwrap().account
                    && status.retrying
                {
                    break;
                }
            }
            let before = state.network_generation_value.load(Ordering::Acquire);
            state.app_lock().unwrap();
            starting.await.unwrap();
            assert!(state.network_generation_value.load(Ordering::Acquire) > before);
            assert!(state.restore_owner.lock().unwrap().is_none());
            assert!(state.app_password_keys_sealed());
            assert!(state.app.store().local_identity().unwrap().is_none());
            let retained = state.app.account_restore_status().unwrap().unwrap();
            assert!(!retained.retrying);
            assert_ne!(retained.phase, AccountRestorePhase::Ready);
            assert!(state.shutdown_network().await.is_clean());
            mailbox.shutdown().await.unwrap();
        })
        .await
        .expect("locking must join the pending restore owner without authorizing it");
    }

    #[tokio::test]
    async fn real_native_restore_hands_off_once_after_mailbox_publication_and_inbox_fetch() {
        timeout(Duration::from_secs(90), async {
            let mailbox_dir = tempfile::tempdir().unwrap();
            let mailbox = MailboxService::start(MailboxServiceConfig::load_or_create(Some(mailbox_dir.path()), EndpointMode::LocalOnly).unwrap()).await.unwrap();
            let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
            let original_dir = tempfile::tempdir().unwrap();
            let original = DesktopState::open_with_network(Some(original_dir.path()), Some(DesktopNetworkConfig::local(route.clone()))).unwrap();
            original.create_seeded_account_fixture(SEED.to_owned()).await.unwrap();
            original.start_network().await;
            original.prepare_friend_invite().await.unwrap();
            // No sibling remains online; recovery must use retained mailbox history.
            assert!(original.shutdown_network().await.is_clean());
            let restored_dir = tempfile::tempdir().unwrap();
            let restored = Arc::new(DesktopState::open_with_network(Some(restored_dir.path()), Some(DesktopNetworkConfig::local(route))).unwrap());
            restored.import_account(SEED.to_owned()).await.unwrap();
            let running = { let restored = Arc::clone(&restored); tokio::spawn(async move { restored.start_network().await }) };
            running.await.unwrap();
            let AccountSnapshot::Ready(account) = restored.snapshot().unwrap().account else { panic!("verified restore must hand off to the normal account"); };
            let status = restored.app.account_restore_status().unwrap().unwrap();
            assert_eq!(status.phase, AccountRestorePhase::Ready);
            let identity = restored.app.store().local_identity().unwrap().unwrap();
            assert!(restore_identity_matches(&status, identity));
            assert_eq!(account.account_id, encode_id(status.account_id.as_bytes()));
            assert!(restored.restore_owner.lock().unwrap().is_none());
            assert!(restored.network.lock().await.is_running());
            let generation = restored.network_generation_value.load(Ordering::Acquire);
            let stale = RestoreOwnerBinding { legacy: false, session_id: restored.session_id, network_generation: generation, owner_generation: 1,
                account_id: status.account_id, device_id: status.device_id, device_generation: status.device_generation, endpoint_id: status.endpoint_id };
            let before = restored.revision();
            assert!(!restored.finish_account_restore(stale, &status).await, "a completed watch cannot hand off twice");
            assert_eq!(restored.revision(), before);
            assert!(restored.shutdown_network().await.is_clean());
            drop(restored);
            let reopened = DesktopState::open(Some(restored_dir.path())).unwrap();
            assert!(matches!(*reopened.account.lock().unwrap(), StartupAccount::Ready(active) if active == identity));
            mailbox.shutdown().await.unwrap();
        }).await.expect("real native restore must not stay silently pending");
    }
}

impl RestoreOwnerBinding {
    fn matches_status(self, status: &AccountRestoreStatus) -> bool {
        self.account_id == status.account_id
            && self.device_id == status.device_id
            && self.device_generation == status.device_generation
            && self.endpoint_id == status.endpoint_id
    }
}

pub(super) struct RestoreOwnerSnapshot {
    binding: RestoreOwnerBinding,
}

impl DesktopState {
    pub(super) async fn begin_legacy_restore(
        &self,
        generation: u64,
        identity: LocalIdentity,
    ) -> bool {
        if !self.app.legacy_account_restore_requested()
            || identity.kind() != hub_store::LocalIdentityKind::Root
            || crate::network::local_device_revoked(&self.app)
        {
            return false;
        }
        let context = NetworkOperationContext {
            session_id: self.session_id,
            network_generation: generation,
            identity,
        };
        {
            let _transition = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) || self.app_locked() == Some(true) {
                return false;
            }
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context) {
                return false;
            }
            if network.shutdown().await.is_err() {
                self.set_network_condition_for_generation(
                    generation,
                    NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown),
                );
                return false;
            }
        }
        let _operation = self.operations.lock().await;
        if !self.network_generation_is_current(generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return false;
        }
        let Ok(mut account) = self.account.lock() else {
            return false;
        };
        if !matches!(*account, StartupAccount::Ready(current) if current == identity) {
            return false;
        }
        *account = StartupAccount::Restoring(identity.account_id());
        drop(account);
        self.announce_restore_progress();
        true
    }
    pub(crate) fn subscribe_restore_progress(&self) -> tokio::sync::watch::Receiver<Option<u64>> {
        self.restore_progress.subscribe()
    }

    fn restore_binding_is_current(&self, binding: RestoreOwnerBinding) -> bool {
        !self.shutting_down.load(Ordering::Acquire)
            && self.session_id == binding.session_id
            && self.network_generation_is_current(binding.network_generation)
            && self.app.account_restore_owner_is_current(binding.owner_generation)
            && self.app_locked() != Some(true)
            && self.account.lock().is_ok_and(|account| matches!(*account, StartupAccount::Restoring(id) if id == binding.account_id))
            && self.restore_owner.lock().is_ok_and(|owner| owner.as_ref().is_some_and(|owner| owner.binding == binding))
    }

    pub(super) fn restore_status_is_owned(&self, status: &AccountRestoreStatus) -> bool {
        let binding = self
            .restore_owner
            .lock()
            .ok()
            .and_then(|owner| owner.as_ref().map(|owner| owner.binding));
        binding.is_some_and(|binding| {
            binding.matches_status(status) && self.restore_binding_is_current(binding)
        })
    }

    fn announce_restore_progress(&self) -> u64 {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.restore_progress.send_replace(Some(revision));
        revision
    }

    async fn apply_restore_progress(
        &self,
        binding: RestoreOwnerBinding,
        status: &AccountRestoreStatus,
    ) -> bool {
        let _operation = self.operations.lock().await;
        if !binding.matches_status(status) || !self.restore_binding_is_current(binding) {
            return false;
        }
        // A queued watch value cannot overwrite a newer journal state.
        if !self
            .app
            .account_restore_status()
            .is_ok_and(|latest| latest.as_ref() == Some(status))
        {
            return false;
        }
        self.announce_restore_progress();
        true
    }

    async fn finish_account_restore(
        &self,
        binding: RestoreOwnerBinding,
        status: &AccountRestoreStatus,
    ) -> bool {
        let _operation = self.operations.lock().await;
        if status.phase != AccountRestorePhase::Ready
            || !binding.matches_status(status)
            || !self.restore_binding_is_current(binding)
        {
            return false;
        }
        if !binding.legacy
            && !self
                .app
                .account_restore_status()
                .is_ok_and(|latest| latest.as_ref() == Some(status))
        {
            return false;
        }
        let Some(identity) = self
            .app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .filter(|identity| restore_identity_matches(status, *identity))
        else {
            return false;
        };
        if !self
            .app
            .activate_local_account()
            .is_ok_and(|active| active == Some(identity))
        {
            return false;
        }
        let Ok(mut account) = self.account.lock() else {
            return false;
        };
        if !matches!(*account, StartupAccount::Restoring(id) if id == binding.account_id)
            || !self.network_generation_is_current(binding.network_generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return false;
        }
        *account = StartupAccount::Ready(identity);
        drop(account);
        self.announce_restore_progress();
        true
    }

    pub(super) async fn drive_account_restore(
        &self,
        generation: u64,
        account_id: AccountId,
        generation_changes: &mut tokio::sync::broadcast::Receiver<u64>,
    ) -> RecoveryDriveOutcome {
        // One driver, including its shutdown/join, across successive native starts.
        let _execution = self.restore_execution.lock().await;
        if !self.network_generation_is_current(generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return RecoveryDriveOutcome::Stale;
        }
        // Ready may have committed just before a lock invalidated its watch.
        // Its scrubbed material cannot be reopened by the pending driver.
        {
            let _operation = self.operations.lock().await;
            if let Ok(Some(status)) = self.app.account_restore_status()
                && status.account_id == account_id
                && let Some(terminal) = terminal_restore_account(&self.app, &status)
                && self.network_generation_is_current(generation)
                && !self.shutting_down.load(Ordering::Acquire)
                && self.app_locked() != Some(true)
                && let Ok(mut account) = self.account.lock()
                && matches!(*account, StartupAccount::Restoring(id) if id == account_id)
            {
                *account = terminal;
                drop(account);
                self.announce_restore_progress();
                return RecoveryDriveOutcome::Ready;
            }
        }
        let Some((mode, mailbox)) = self.network.lock().await.restore_bootstrap_config() else {
            return RecoveryDriveOutcome::Fatal;
        };
        let legacy = self
            .app
            .account_restore_status()
            .is_ok_and(|status| status.is_none())
            && self.app.legacy_account_restore_requested();
        let started = if legacy {
            AccountRestoreRuntime::start_legacy(Arc::clone(&self.app), mode, &mailbox).await
        } else {
            AccountRestoreRuntime::start(Arc::clone(&self.app), mode, &mailbox).await
        };
        let runtime = match started {
            Ok(runtime) => runtime,
            Err(_) => {
                self.announce_restore_progress();
                return RecoveryDriveOutcome::Fatal;
            }
        };
        let initial = runtime.status();
        let binding = RestoreOwnerBinding {
            legacy: runtime.is_legacy(),
            session_id: self.session_id,
            network_generation: generation,
            owner_generation: runtime.owner_generation(),
            account_id,
            device_id: initial.device_id,
            device_generation: initial.device_generation,
            endpoint_id: initial.endpoint_id,
        };
        if initial.account_id != account_id
            || !self.network_generation_is_current(generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            let _ = runtime.shutdown().await;
            return RecoveryDriveOutcome::Stale;
        }
        if let Ok(mut owner) = self.restore_owner.lock() {
            *owner = Some(RestoreOwnerSnapshot { binding });
        }
        let mut statuses = runtime.subscribe();
        let mut ready = None;
        let outcome = loop {
            if !self.restore_binding_is_current(binding) {
                break RecoveryDriveOutcome::Stale;
            }
            let status = statuses.borrow_and_update().clone();
            if !binding.matches_status(&status) {
                break RecoveryDriveOutcome::Stale;
            }
            if status.phase == AccountRestorePhase::Ready {
                ready = Some(status);
                break RecoveryDriveOutcome::Ready;
            }
            self.apply_restore_progress(binding, &status).await;
            tokio::select! {
                biased;
                changed = generation_changes.recv() => {
                    if changed.is_err() || !self.restore_binding_is_current(binding) { break RecoveryDriveOutcome::Stale; }
                }
                changed = statuses.changed() => { if changed.is_err() { break RecoveryDriveOutcome::Fatal; } }
            }
        };
        // Join the restoring transport before opening the normal account endpoint.
        // A generation/lock change during this join still invalidates the Ready watch.
        let joined = runtime.shutdown().await.is_ok();
        let outcome = if let Some(status) = ready {
            if joined && self.finish_account_restore(binding, &status).await {
                RecoveryDriveOutcome::Ready
            } else {
                if !joined {
                    self.set_network_condition_for_generation(
                        generation,
                        NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown),
                    );
                }
                RecoveryDriveOutcome::Stale
            }
        } else {
            outcome
        };
        if let Ok(mut owner) = self.restore_owner.lock()
            && owner.as_ref().is_some_and(|owner| owner.binding == binding)
        {
            *owner = None;
        }
        if self.network_generation_is_current(generation)
            && !self.shutting_down.load(Ordering::Acquire)
        {
            self.announce_restore_progress();
        }
        outcome
    }
}
