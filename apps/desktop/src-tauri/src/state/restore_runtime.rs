//! Native projection and cancellation of the App-owned restore driver.
//! The journal attempt counter changes with progress; this owner binding does not.
use super::*;
use hub_app::{
    AccountRestoreLocalHandoff, AccountRestorePhase, AccountRestoreRuntime, AccountRestoreStatus,
};
use hub_core::ids::{DeviceId, IrohEndpointId};
use hub_core::sync::LockExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RestoreOwnerBinding {
    root_reconcile: bool,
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

    use tokio::time::{Duration, timeout};
    const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    async fn reopen(open: impl Fn() -> Result<DesktopState, DesktopOpenError>) -> DesktopState {
        timeout(hub_app::MAILBOX_FETCH_SHUTDOWN, async {
            loop {
                match open() {
                    Ok(state) => break state,
                    Err(DesktopOpenError::Store(StoreError::DataDirLocked(_))) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("restored store could not reopen: {error}"),
                }
            }
        })
        .await
        .expect("fenced local jobs must release the store before reopening")
    }

    // Native-boundary fixture: real signed history/Store verification and
    // installed device credentials; friend transport itself is covered in App.
    async fn installed_offline_restore() -> (tempfile::TempDir, Arc<DesktopState>) {
        use hub_core::{
            friend_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
            governance::GovernanceRefs,
            hub_card::HubCardUnsigned,
            manifest_authority::ManifestAuthorityCommitment,
            wire::WireVersion,
        };
        use hub_crypto::{AccountMnemonic, DeviceKeyBundle, OsEntropy, VaultRecordKind};
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(
            DesktopState::open_with_network(
                Some(directory.path()),
                Some(DesktopNetworkConfig::local()),
            )
            .unwrap(),
        );
        state
            .import_account_with_password(
                SEED.to_owned(),
                Some(zeroize::Zeroizing::new("native offline restore".to_owned())),
            )
            .await
            .unwrap();
        if state.app_password_keys_sealed() {
            state
                .app_unlock("native offline restore".to_owned())
                .await
                .unwrap();
        }
        let pending = state
            .app
            .store()
            .pending_restore_material()
            .unwrap()
            .unwrap();
        let status = pending.status();
        let root = AccountMnemonic::import(SEED)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mut entropy = OsEntropy;
        let old = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let old_endpoint = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&[241; 32])
                .public()
                .as_bytes(),
        );
        let governance = vec![
            root.authorize_device(&old, old_endpoint, GovernanceRefs::new(vec![]).unwrap(), 0)
                .unwrap(),
        ];
        let complete =
            hub_viewbase::validate_complete_governance(status.account_id, &governance).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let card = old
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: status.account_id,
                rotation_epoch: 1,
                signer_device_id: old.device_id(),
                signer_device_generation: old.generation(),
                signer_public_key: old.signing_key().public_key(),
                iroh_endpoint_id: old_endpoint,
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap();
        let snapshot = RecoveryReadSnapshot {
            version: WireVersion::new(),
            request_id: [185; 16],
            account_id: status.account_id,
            service_endpoint_id: old_endpoint,
            claimant_endpoint_id: status.endpoint_id,
            nonce: pending.nonce(),
            commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &manifest,
                &governance,
            )
            .unwrap(),
            manifest: manifest.clone(),
            card,
            routes: RecoveryRoutes::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        let verified = state
            .app
            .store()
            .prepare_account_restore_history(&snapshot, &governance)
            .unwrap();
        let opened = state
            .app
            .store()
            .vault()
            .unlock_device_password(
                hub_store::VaultKey::new(status.account_id, VaultRecordKind::Device),
                &hub_crypto::VaultPassword::new("native offline restore"),
                100,
            )
            .unwrap();
        let child = root
            .authorize_pending_device_payload(
                hub_core::governance::DeviceAuthorizedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    device_id: opened.device().device_id(),
                    device_generation: opened.device().generation(),
                    signing_public_key: opened.device().signing_key().public_key(),
                    encryption_public_key: opened.device().encryption_key().public_key(),
                    iroh_endpoint_id: status.endpoint_id,
                },
                manifest.id_body.governance_heads.clone(),
                1,
            )
            .unwrap();
        let activation = opened
            .device()
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: status.account_id,
                    device_id: opened.device().device_id(),
                    device_generation: opened.device().generation(),
                    authorization_op_id: child.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                        &child,
                        &snapshot.commitment,
                    )
                    .unwrap(),
                },
                GovernanceRefs::new(vec![child.unsigned.governance_op_id]).unwrap(),
                child
                    .unsigned
                    .id_body
                    .logical_height
                    .checked_add(1)
                    .unwrap(),
            )
            .unwrap();
        let installed = state
            .app
            .store()
            .finalize_account_restore(
                status.attempt_generation,
                &verified,
                &child,
                &activation,
                opened.opened_binding().unwrap(),
                100,
            )
            .unwrap();
        state
            .app
            .store()
            .update_account_restore(
                installed.status.attempt_generation,
                hub_store::AccountRestoreJournalPhase::Incomplete,
                Some(hub_store::AccountRestoreJournalReason::MailboxUnavailable),
                None,
                false,
            )
            .unwrap();
        (directory, state)
    }

    #[tokio::test]
    async fn native_start_empty_reports_a_damaged_window_without_acknowledging_it() {
        let (_directory, state) = installed_offline_restore().await;
        state
            .app
            .store()
            .write_raw_restore_backup_search_window(&[0; 3])
            .unwrap();
        assert!(matches!(
            state.start_account_restore_empty(),
            Err(DesktopStateError::StateUnavailable)
        ));
        assert!(!state.app.account_restore_start_empty_requested());
        assert!(state.app.store().restore_backup_search_window().is_err());
    }

    #[tokio::test]
    async fn native_verified_offline_restore_hands_off_once_and_restarts_without_mailbox_ready() {
        timeout(Duration::from_secs(90), async {
            let (directory, state) = installed_offline_restore().await;
            let identity = state.app.store().local_identity().unwrap().unwrap();
            state.start_network().await;
            assert!(matches!(*state.account.lock().unwrap(), StartupAccount::Ready(current) if current == identity));
            assert!(state.restore_owner.lock().unwrap().is_none());
            assert_eq!(state.network.lock().await.running_identity(), Some(identity));
            assert!(
                state
                    .app
                    .store()
                    .hub_cards()
                    .local_route_for_authority_refresh(identity.account_id())
                    .unwrap()
                    .is_some(),
                "a locally handed-off account still publishes its route"
            );
            let status = state.app.account_restore_status().unwrap().unwrap();
            assert_ne!(status.phase, AccountRestorePhase::Ready);
            // An attempt under way has no reason yet, only that it is retrying.
            let reason = loop {
                let AccountSnapshot::Ready(ready) = state.snapshot().unwrap().account else { panic!("local account must be usable"); };
                let mailbox = ready.mailbox_recovery.expect("the mailbox part still runs");
                if let Some(reason) = mailbox.reason { break reason; }
                assert!(mailbox.retrying);
                tokio::time::sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(reason, "mailbox_unavailable");
            // The trusted-friend offer still appears after the local handoff.
            assert!(state.restore_backup_available().unwrap());
            let stale = RestoreOwnerBinding { root_reconcile: false, session_id: state.session_id,
                network_generation: state.network_generation_value.load(Ordering::Acquire), owner_generation: 1,
                account_id: status.account_id, device_id: status.device_id,
                device_generation: status.device_generation, endpoint_id: status.endpoint_id };
            assert!(!state.finish_account_restore(stale, &status).await);
            state.start_network().await;
            assert_eq!(state.network.lock().await.running_identity(), Some(identity));
            // A Ready-local lock also cancels the live service retry epoch.
            state.app_lock().unwrap();
            assert!(!state.app.account_restore_status().unwrap().unwrap().retrying);
            assert!(state.shutdown_network().await.is_clean());

            drop(state);
            let reopened = Arc::new(reopen(|| DesktopState::open_with_network(Some(directory.path()),
                Some(DesktopNetworkConfig::local()))).await);
            assert!(matches!(*reopened.account.lock().unwrap(), StartupAccount::Restoring(_)));
            assert_ne!(reopened.app.account_restore_status().unwrap().unwrap().phase, AccountRestorePhase::Ready);
            // The historical marker alone stays Restoring. Unlock/start creates
            // a new owner and a fresh Store witness against current authority.
            reopened.app_unlock("native offline restore".to_owned()).await.unwrap();
            reopened.start_network().await;
            assert!(matches!(*reopened.account.lock().unwrap(), StartupAccount::Ready(current) if current == identity));
            assert_eq!(reopened.network.lock().await.running_identity(), Some(identity));
            assert_ne!(reopened.app.account_restore_status().unwrap().unwrap().phase, AccountRestorePhase::Ready);
            assert!(reopened.shutdown_network().await.is_clean());
        }).await.expect("native offline handoff must stop its temporary owner");
    }

    #[tokio::test]
    async fn native_joined_local_handoff_rejects_lock_successor_and_stale_network_owner() {
        timeout(Duration::from_secs(90), async {
            for fence in [0, 1, 2] {
                let (_directory, state) = installed_offline_restore().await;
                let mode = state
                    .network
                    .lock()
                    .await
                    .restore_bootstrap_config()
                    .unwrap();
                let runtime = AccountRestoreRuntime::start(Arc::clone(&state.app), mode)
                    .await
                    .unwrap();
                let status = runtime.status();
                let binding = RestoreOwnerBinding {
                    root_reconcile: false,
                    session_id: state.session_id,
                    network_generation: state.network_generation_value.load(Ordering::Acquire),
                    owner_generation: runtime.owner_generation(),
                    account_id: status.account_id,
                    device_id: status.device_id,
                    device_generation: status.device_generation,
                    endpoint_id: status.endpoint_id,
                };
                *state.restore_owner.lock().unwrap() = Some(RestoreOwnerSnapshot { binding });
                let handoff = runtime.shutdown_into_local_handoff().await.unwrap();
                let successor = match fence {
                    0 => {
                        state.app_lock().unwrap();
                        None
                    }
                    1 => Some(
                        AccountRestoreRuntime::start(Arc::clone(&state.app), mode)
                            .await
                            .unwrap(),
                    ),
                    _ => {
                        state.begin_network_generation();
                        None
                    }
                };
                let before = state.revision();
                assert!(!state.finish_account_restore_local(binding, handoff).await);
                assert_eq!(state.revision(), before);
                assert!(!state.network.lock().await.is_running());
                assert!(matches!(
                    *state.account.lock().unwrap(),
                    StartupAccount::Restoring(_)
                ));
                if let Some(successor) = successor {
                    successor.shutdown().await.unwrap();
                }
            }
        })
        .await
        .expect("joined local handoff must honor every native fence");
    }

    #[tokio::test]
    async fn native_restore_owner_is_visible_and_shutdown_joins_without_ready() {
        timeout(Duration::from_secs(30), async {
            let account_dir = tempfile::tempdir().unwrap();
            let state = Arc::new(
                DesktopState::open_with_network(
                    Some(account_dir.path()),
                    Some(DesktopNetworkConfig::local()),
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
            root_reconcile: false,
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
            let account_dir = tempfile::tempdir().unwrap();
            let state = Arc::new(
                DesktopState::open_with_network(
                    Some(account_dir.path()),
                    Some(DesktopNetworkConfig::local()),
                )
                .unwrap(),
            );
            state
                .import_account_with_password(
                    SEED.to_owned(),
                    Some(zeroize::Zeroizing::new("restore password".to_owned())),
                )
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
        })
        .await
        .expect("locking must join the pending restore owner without authorizing it");
    }

    #[tokio::test]
    async fn real_native_restore_hands_off_once_after_mailbox_publication_and_inbox_fetch() {
        let mailbox = crate::state::mailbox_test_support::Mailbox::new().await;
        timeout(Duration::from_secs(90), async {


            let original_dir = tempfile::tempdir().unwrap();
            let original = DesktopState::open_with_network(Some(original_dir.path()), Some(DesktopNetworkConfig::local())).unwrap();
            original.create_seeded_account_fixture(SEED.to_owned()).await.unwrap();
            mailbox.configure(&original).await;
            original.start_network().await;
            original.prepare_friend_invite().await.unwrap();
            mailbox.wait_published(&original).await;
            // No sibling remains online; recovery must use retained mailbox history.
            assert!(original.shutdown_network().await.is_clean());
            let restored_dir = tempfile::tempdir().unwrap();
            let restored = Arc::new(DesktopState::open_with_network(Some(restored_dir.path()), Some(DesktopNetworkConfig::local())).unwrap());
            mailbox.configure(&restored).await;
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
            let stale = RestoreOwnerBinding { root_reconcile: false, session_id: restored.session_id, network_generation: generation, owner_generation: 1,
                account_id: status.account_id, device_id: status.device_id, device_generation: status.device_generation, endpoint_id: status.endpoint_id };
            let before = restored.revision();
            assert!(!restored.finish_account_restore(stale, &status).await, "a completed watch cannot hand off twice");
            assert_eq!(restored.revision(), before);
            assert!(restored.shutdown_network().await.is_clean());
            drop(restored);
            let reopened = reopen(|| DesktopState::open(Some(restored_dir.path()))).await;
            assert!(matches!(*reopened.account.lock().unwrap(), StartupAccount::Ready(active) if active == identity));

        }).await.expect("real native restore must not stay silently pending");
        mailbox.shutdown().await;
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
    pub(super) async fn begin_root_reconcile_restore(
        &self,
        generation: u64,
        identity: LocalIdentity,
    ) -> bool {
        if !self.app.root_reconcile_restore_requested()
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
        let _operation = self.operations.write().await;
        if !self.network_generation_is_current(generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return false;
        }
        let mut account = self.account.lock_unpoisoned();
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
            && self
                .app
                .account_restore_owner_is_current(binding.owner_generation)
            && self.app_locked() != Some(true)
            && matches!(*self.account.lock_unpoisoned(), StartupAccount::Restoring(id) if id == binding.account_id)
            && self
                .restore_owner
                .lock()
                .is_ok_and(|owner| owner.as_ref().is_some_and(|owner| owner.binding == binding))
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
        let _operation = self.operations.write().await;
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
        let _operation = self.operations.write().await;
        if status.phase != AccountRestorePhase::Ready
            || !binding.matches_status(status)
            || !self.restore_binding_is_current(binding)
        {
            return false;
        }
        if !binding.root_reconcile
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
        let mut account = self.account.lock_unpoisoned();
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

    async fn finish_account_restore_local(
        &self,
        binding: RestoreOwnerBinding,
        handoff: AccountRestoreLocalHandoff,
    ) -> bool {
        let _operation = self.operations.write().await;
        let status = handoff.status();
        if binding.root_reconcile
            || handoff.owner_generation() != binding.owner_generation
            || !binding.matches_status(status)
            || !self.restore_binding_is_current(binding)
            || !self
                .app
                .account_restore_status()
                .is_ok_and(|latest| latest.as_ref() == Some(status))
        {
            return false;
        }
        let mut account = self.account.lock_unpoisoned();
        if !matches!(*account, StartupAccount::Restoring(id) if id == binding.account_id)
            || !self.network_generation_is_current(binding.network_generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return false;
        }
        // The joined capability revalidates current authority and the exact opened
        // device vault. No credentials or recovery words enter native state.
        let Ok(activated) = self.app.consume_account_restore_local_handoff(handoff) else {
            return false;
        };
        if activated.identity.account_id() != binding.account_id
            || activated.identity.device_id() != binding.device_id
            || activated.identity.device_generation() != binding.device_generation
            || activated.identity.iroh_endpoint_id() != binding.endpoint_id
            || !self.network_generation_is_current(binding.network_generation)
            || self.shutting_down.load(Ordering::Acquire)
            || self.app_locked() == Some(true)
        {
            return false;
        }
        *account = StartupAccount::Ready(activated.identity);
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
            let _operation = self.operations.write().await;
            if let Ok(Some(status)) = self.app.account_restore_status()
                && status.account_id == account_id
                && let Some(terminal) = terminal_restore_account(&self.app, &status)
                && self.network_generation_is_current(generation)
                && !self.shutting_down.load(Ordering::Acquire)
                && self.app_locked() != Some(true)
                && let mut account = self.account.lock_unpoisoned()
                && matches!(*account, StartupAccount::Restoring(id) if id == account_id)
            {
                *account = terminal;
                drop(account);
                self.announce_restore_progress();
                return RecoveryDriveOutcome::Ready;
            }
        }
        let Some(mode) = self.network.lock().await.restore_bootstrap_config() else {
            return RecoveryDriveOutcome::Fatal;
        };
        let root_reconcile = self
            .app
            .account_restore_status()
            .is_ok_and(|status| status.is_none())
            && self.app.root_reconcile_restore_requested();
        let started = if root_reconcile {
            AccountRestoreRuntime::start_root_reconcile(Arc::clone(&self.app), mode).await
        } else {
            AccountRestoreRuntime::start(Arc::clone(&self.app), mode).await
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
            root_reconcile: runtime.is_root_reconcile(),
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
        let mut start_empty = self.app.subscribe_account_restore_start_empty();
        let mut ready = None;
        let mut local_handoff = false;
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
            // A mailbox outage may follow a real verified authority install.
            // Only the App/Store capability can authorize its local handoff.
            // #179 "Start empty": the person enters once the device is authorized on the
            // verified history; the restore service finishes the mailbox part in the background.
            let start_empty_ready = *start_empty.borrow_and_update()
                && matches!(
                    status.phase,
                    AccountRestorePhase::Activating | AccountRestorePhase::Incomplete
                );
            if !binding.root_reconcile
                && (start_empty_ready
                    || (status.phase == AccountRestorePhase::Incomplete
                        && status.reason
                            == Some(hub_app::AccountRestoreReason::MailboxUnavailable)))
                && self.app.store().local_identity().is_ok_and(|identity| {
                    identity.is_some_and(|identity| restore_identity_matches(&status, identity))
                })
            {
                local_handoff = true;
                break RecoveryDriveOutcome::Ready;
            }
            self.apply_restore_progress(binding, &status).await;
            tokio::select! {
                biased;
                changed = generation_changes.recv() => {
                    if changed.is_err() || !self.restore_binding_is_current(binding) { break RecoveryDriveOutcome::Stale; }
                }
                changed = statuses.changed() => { if changed.is_err() { break RecoveryDriveOutcome::Fatal; } }
                Ok(()) = start_empty.changed() => {}
            }
        };
        // Join the restoring transport before opening the normal account endpoint.
        // A generation/lock change during this join still invalidates the Ready watch.
        let (joined, local) = if local_handoff {
            match runtime.shutdown_into_local_handoff().await {
                Ok(handoff) => (true, Some(handoff)),
                Err(_) => (false, None),
            }
        } else {
            (runtime.shutdown().await.is_ok(), None)
        };
        let outcome = if let Some(handoff) = local {
            if self.finish_account_restore_local(binding, handoff).await {
                RecoveryDriveOutcome::Ready
            } else {
                RecoveryDriveOutcome::Stale
            }
        } else if local_handoff {
            RecoveryDriveOutcome::Stale
        } else if let Some(status) = ready {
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

    /// #179 "Start empty": a pending restore enters as soon as its device is authorized on a
    /// verified history; after Ready the backup search stops holding the restore step. Every
    /// authority check stays: without a complete verified history the restore keeps waiting.
    pub fn start_account_restore_empty(&self) -> Result<AppSnapshot, DesktopStateError> {
        self.require_app_unlocked()?;
        if !self.app.start_account_restore_empty() {
            return Err(DesktopStateError::StateUnavailable);
        }
        let revision = self.announce_restore_progress();
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        self.snapshot_for(account, revision)
    }

    /// Drops a staged restore that installed nothing and returns this device
    /// to onboarding: wrong recovery words, or history no mailbox or friend
    /// ever answered. The restore driver is invalidated and joined first.
    /// Refused as `AccountExists` once the restore installed authority.
    pub async fn abandon_account_restore(&self) -> Result<AppSnapshot, DesktopStateError> {
        self.require_app_unlocked()?;
        {
            let _operation = self.operations.write().await;
            let account = *self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            if !matches!(account, StartupAccount::Restoring(_)) {
                return Err(DesktopStateError::AccountExists);
            }
            self.app.lock_pending_account_restore();
            self.begin_network_generation();
        }
        // The driver wakes on the generation change; its gate frees once its
        // transport and retry children have joined.
        drop(self.restore_execution.lock().await);
        let _operation = self.operations.write().await;
        if !self
            .account
            .lock()
            .is_ok_and(|account| matches!(*account, StartupAccount::Restoring(_)))
        {
            return Err(DesktopStateError::AccountExists);
        }
        self.app
            .abandon_account_restore()
            .await
            .map_err(|error| match error {
                hub_app::AccountRestoreError::Store(StoreError::IdentityInitConflict) => {
                    DesktopStateError::AccountExists
                }
                _ => DesktopStateError::AccountInitialization,
            })?;
        let account = {
            let mut account = self
                .account
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?;
            *account = StartupAccount::Uninitialized;
            *account
        };
        let revision = self.announce_restore_progress();
        self.snapshot_for(account, revision)
    }
}
