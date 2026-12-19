//! Interrupted desktop approvals with a real, unlocked root and live account handler.
use super::*;
use crate::{AccountNetworkSupervisor, AccountPairingApprovalError, PairingOrigin};
use hub_core::pairing_recovery::PairingRecoveryDeviceSelector;
use hub_crypto::{DeviceKeyBundle, OsEntropy, prepare_pairing_recovery_request};
use hub_net::PairingRecoveryClient;

struct Owner {
    app: Arc<HubApp>,
    network: AccountNetworkSupervisor,
    directory: tempfile::TempDir,
}

struct Pending {
    device: DeviceKeyBundle,
    transport: SecretKey,
    authorized: crate::AuthorizedPairingDevice,
    proposal: hub_core::pairing::PairingAuthorizationProposal,
    qr: hub_core::pairing::PairingQrPayload,
}

impl Owner {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_seeded_password_account_fixture(MNEMONIC, &VaultPassword::new("pairing-review"));
        let network = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        Self {
            app,
            network,
            directory,
        }
    }

    async fn restart(self) -> Self {
        self.network.shutdown().await.unwrap();
        drop(self.app);
        let directory = self.directory;
        // As in the crash fixture, wait only for shutdown's last store handle.
        let app = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match HubApp::open(Some(directory.path())) {
                    Ok(app) => break Arc::new(app),
                    Err(hub_store::StoreError::DataDirLocked(_)) => {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    Err(error) => panic!("the approver must reopen: {error}"),
                }
            }
        })
        .await
        .expect("the stopped approver releases its store");
        let identity = app.store().local_identity().unwrap().unwrap();
        let device = app
            .store()
            .vault()
            .load(hub_store::VaultKey::new(
                identity.account_id(),
                hub_crypto::VaultRecordKind::Device,
            ))
            .unwrap();
        app.open_initial_app_password_vault(
            identity,
            device.record(),
            &VaultPassword::new("pairing-review"),
        )
        .unwrap();
        let network = AccountNetworkSupervisor::start(Arc::clone(&app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        Self {
            app,
            network,
            directory,
        }
    }

    async fn approve(&self) -> Pending {
        let runtime = self.network.active_runtime().unwrap();
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let transport = SecretKey::from_bytes(
            &IrohEndpointSecret::generate(&mut OsEntropy)
                .unwrap()
                .to_bytes(),
        );
        let mut qr = Fixture::new().qr_payload();
        qr.offer.initiator_device_id = device.device_id();
        qr.offer.initiator_endpoint_id =
            hub_core::ids::IrohEndpointId::from_bytes(*transport.public().as_bytes());
        qr.offer.encryption_public_key = device.encryption_key().public_key();
        qr.offer.signing_public_key = device.signing_key().public_key();
        let now = hub_core::time::unix_now_ms().unwrap();
        qr.offer.expires_at_ms = now + PAIRING_SESSION_CONTROL_TTL_MS;
        let prepared = self
            .app
            .prepare_pairing_transcript_for_active_device(
                runtime.identity(),
                runtime.endpoint(),
                &runtime.signing_device(),
                &qr,
                now,
                &mut OsEntropy,
            )
            .unwrap();
        let transcript = prepared.transcript().clone();
        let proposal = create_pairing_authorization_proposal(&device, &transcript, None).unwrap();
        let approval = self.app.pairing_approval();
        let ceremony = approval
            .prepare_root_authorization(ReceivedPairingAuthorization {
                proposal: verify_pairing_authorization_proposal(&proposal, &transcript).unwrap(),
                transcript,
                clock: Arc::new(crate::SystemPairingClock::new()),
                confirmed: crate::pairing_comparison::confirmed_for_test(),
            })
            .unwrap();
        let (authorized, root) = approval
            .authorize_with_root(
                self.app.unlock_local_root_platform_user().await.unwrap(),
                ceremony,
            )
            .unwrap();
        root.lock();
        self.app.record_pairing_withdrawal(&authorized);
        self.app.activate_local_account().unwrap().unwrap();
        Pending {
            device,
            transport,
            authorized,
            proposal,
            qr,
        }
    }

    fn status(&self, pending: &Pending) -> crate::DeviceAuthorityStatus {
        self.app
            .devices()
            .list()
            .unwrap()
            .devices
            .into_iter()
            .find(|entry| entry.device_id == pending.device.device_id())
            .unwrap()
            .status
    }

    async fn recover(
        &self,
        pending: &Pending,
        activation: Option<hub_core::governance::GovernanceEnvelope>,
    ) -> Result<hub_net::PairingRecoveryInstallSession, hub_net::PairingRecoveryClientError> {
        let runtime = self.network.active_runtime().unwrap();
        let identity = runtime.identity();
        let client = EndpointConfig::new(pending.transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let prepared = prepare_pairing_recovery_request(
            &pending.device,
            &pending.authorized.transcript,
            &pending.proposal,
            PairingRecoveryDeviceSelector {
                account_id: identity.account_id(),
                device_id: identity.device_id(),
                device_generation: identity.device_generation(),
            },
            identity.iroh_endpoint_id(),
            &mut OsEntropy,
        )
        .unwrap()
        .with_activation(activation);
        PairingRecoveryClient::new()
            .begin(
                &client,
                runtime.endpoint_addr(),
                &pending.device,
                prepared,
                runtime.signing_device().signing_key().public_key(),
                &mut OsEntropy,
            )
            .await
    }
}

#[tokio::test]
async fn review_restart_before_activation_still_serves_bootstrap() {
    let owner = Owner::new().await;
    let pending = owner.approve().await;
    let owner = owner.restart().await;
    let session = owner
        .recover(&pending, None)
        .await
        .expect("the restarted approver must still serve the bootstrap");
    assert_eq!(
        session.opened().bundle().authorization_operation_id,
        pending
            .authorized
            .bootstrap_report()
            .authorization_operation_id
    );
    assert_eq!(
        owner.status(&pending),
        crate::DeviceAuthorityStatus::Pending
    );
    drop(session);
    owner.network.shutdown().await.unwrap();
}

#[tokio::test]
async fn review_same_code_after_interrupted_refresh_keeps_resume_working() {
    let mut owner = Owner::new().await;
    let pending = owner.approve().await;
    // The route refresh did not run after the committed approval. Even if
    // cleanup is due, the same code must not trigger its own withdrawal.
    owner.app.expire_pairing_withdrawals_for_test();
    let retried = owner
        .network
        .begin_pairing_approval(&pending.qr, PairingOrigin::ScannedOffer)
        .await;
    assert!(matches!(
        retried,
        Err(AccountPairingApprovalError::Approval(error))
            if matches!(*error, PairingApprovalError::CodeAlreadyUsed)
    ));
    assert_eq!(
        owner.status(&pending),
        crate::DeviceAuthorityStatus::Pending
    );
    owner.recover(&pending, None).await.unwrap();
    owner.network.shutdown().await.unwrap();
}

#[tokio::test]
async fn review_failed_withdrawal_neither_blocks_new_pairing_nor_loses_old_record() {
    let mut owner = Owner::new().await;
    let old = owner.approve().await;
    owner.app.expire_pairing_withdrawals_for_test();
    // Exhaust one four-attempt cleanup pass. The next pass also goes
    // stale once and must retry before it can settle this generation.
    crate::device_management::fail_next_withdrawals(old.device.device_id(), 5);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let joiner = crate::PendingDevicePairing::start(
        app,
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let qr = hub_core::pairing_code::decode_pairing_qr(joiner.pairing_code().unwrap()).unwrap();
    let begun = owner
        .network
        .begin_pairing_approval(&qr, PairingOrigin::ScannedOffer)
        .await
        .expect("old cleanup must not block a new code");
    begun.abandon().await;
    drop(joiner);
    let fresh = owner.approve().await;
    assert_eq!(owner.status(&old), crate::DeviceAuthorityStatus::Pending);
    assert!(owner.app.finish_pairing_withdrawals().await.unwrap());
    assert_eq!(owner.status(&old), crate::DeviceAuthorityStatus::Revoked);
    assert_eq!(owner.status(&fresh), crate::DeviceAuthorityStatus::Pending);
    owner.network.shutdown().await.unwrap();
}

#[tokio::test]
async fn review_removed_after_activation_gets_a_specific_response_on_resume() {
    let owner = Owner::new().await;
    let pending = owner.approve().await;
    let runtime = owner.network.active_runtime().unwrap();
    let delivery = owner
        .app
        .pairing_approval()
        .prepare_bootstrap(runtime.signing_device(), &pending.authorized)
        .unwrap();
    let bundle = delivery.source.bundle();
    let account_id = pending.authorized.account_id();
    let device_id = pending.device.device_id();
    let generation = pending.device.generation();
    let activation = pending
        .device
        .signing_key()
        .activate_device(
            hub_core::governance::DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                device_id,
                device_generation: generation,
                authorization_op_id: bundle.authorization_operation_id,
                bootstrap_hash: delivery.source.bootstrap_hash(),
            },
            GovernanceRefs::new(vec![bundle.authorization_operation_id]).unwrap(),
            bundle
                .authorization_operation
                .unsigned
                .id_body
                .logical_height
                + 1,
        )
        .unwrap();
    let authority =
        crate::pairing_activation::accept_pairing_activation(owner.app.store(), &activation)
            .unwrap();
    owner.app.install_current_authority(&authority).unwrap();
    owner.app.expire_pairing_withdrawals_for_test();
    assert!(owner.app.finish_pairing_withdrawals().await.unwrap());
    assert_eq!(owner.status(&pending), crate::DeviceAuthorityStatus::Active);
    let removal = owner
        .app
        .devices()
        .prepare_revoke(device_id, generation)
        .unwrap();
    owner
        .app
        .devices()
        .commit_revoke(
            owner.app.unlock_local_root_platform_user().await.unwrap(),
            removal,
        )
        .unwrap();
    let before = owner.app.store().governance().frontier(account_id).unwrap();
    let error = owner.recover(&pending, Some(activation)).await.unwrap_err();
    assert!(matches!(
        error,
        hub_net::PairingRecoveryClientError::Withdrawn
    ));
    assert_eq!(
        owner.app.store().governance().frontier(account_id).unwrap(),
        before
    );
    assert_eq!(
        owner.status(&pending),
        crate::DeviceAuthorityStatus::Revoked
    );
    owner.network.shutdown().await.unwrap();
}

#[tokio::test]
async fn review_withdrawn_joiner_gets_a_specific_response_without_bootstrap() {
    let owner = Owner::new().await;
    let pending = owner.approve().await;
    owner.app.expire_pairing_withdrawals_for_test();
    assert!(owner.app.finish_pairing_withdrawals().await.unwrap());
    assert_eq!(
        owner.status(&pending),
        crate::DeviceAuthorityStatus::Revoked
    );
    let error = owner.recover(&pending, None).await.unwrap_err();
    assert_eq!(error.to_string(), "pairing approval withdrawn");
    owner.network.shutdown().await.unwrap();
}
