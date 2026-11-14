//! SW-17: the approver crashes after it committed the new device and before the device holds
//! its credentials. The joiner still runs; the approver comes back and the user approves the
//! same code again.

use std::{path::Path, sync::Arc, time::Duration};

use hub_core::pairing_code::decode_pairing_qr;
use hub_crypto::OsEntropy;
use hub_net::{EndpointConfig, EndpointMode, PairingClient};
use iroh::SecretKey;

use crate::{
    AccountNetworkSupervisor, DeviceAuthorityStatus, HubApp, InitialVaultProtector,
    PendingDevicePairing,
};

const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
    abandon abandon abandon about";

/// The app goes without closing its store, as a killed process does: the store's drop skips
/// its closing commit on a panicking thread.
fn crash(app: Arc<HubApp>) {
    assert_eq!(
        Arc::strong_count(&app),
        1,
        "nothing else holds the approver"
    );
    let crashed = std::thread::spawn(move || {
        let _app = app;
        panic!("simulated crash: the approver goes without closing its store");
    })
    .join();
    assert!(crashed.is_err());
}

async fn reopen(directory: &Path) -> Arc<HubApp> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match HubApp::open(Some(directory)) {
                Ok(app) => break Arc::new(app),
                Err(hub_store::StoreError::DataDirLocked(_)) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("the approver's store must reopen: {error}"),
            }
        }
    })
    .await
    .expect("the crashed approver releases its data directory")
}

fn wall_ms() -> u64 {
    hub_core::time::unix_now_ms().unwrap()
}

#[tokio::test]
async fn an_approver_crash_after_its_commit_ends_with_the_joiner_holding_the_one_new_device() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let approver_directory = tempfile::tempdir().unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let account_id = approver
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let mailbox =
            EndpointConfig::new(SecretKey::from_bytes(&[0x5d; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .unwrap();

        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
        let joiner_task = tokio::spawn(pending.complete_with_match_for_test());

        // The approval up to its durable commit of the new device, as `approve_pairing` runs it.
        let node = approver
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let prepared = approver
            .prepare_pairing_transcript(&node, &qr, wall_ms(), &mut OsEntropy)
            .unwrap();
        PairingClient::new()
            .confirm_with_authority_pages(
                node.endpoint(),
                prepared.destination(),
                prepared.transcript(),
                prepared.authority_pages(),
                &qr.session_secret,
                node.shared_signing_device().encryption_key(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let secret = PairingClient::new()
            .compare(
                node.endpoint(),
                prepared.destination(),
                prepared.transcript(),
                None,
                &mut OsEntropy,
            )
            .await
            .unwrap();
        loop {
            match PairingClient::new()
                .confirm_comparison(
                    node.endpoint(),
                    prepared.destination(),
                    prepared.transcript(),
                    &secret,
                )
                .await
                .unwrap()
            {
                hub_net::PairingComparisonPoll::Confirmed(_) => break,
                hub_net::PairingComparisonPoll::Pending(_) => {}
            }
        }
        let (joined_device, authorization_operation_id) = {
            let approval = approver.pairing_approval();
            let received = approval
                .request_authorization(
                    crate::pairing_comparison::confirmed_for_test(),
                    node.endpoint(),
                    prepared.destination(),
                    prepared.transcript().clone(),
                )
                .await
                .unwrap();
            let ceremony = approval.prepare_root_authorization(received).unwrap();
            let authorized = approval
                .authorize_with_root(approver.unlock_local_root_windows().unwrap(), ceremony)
                .unwrap()
                .0;
            approver.activate_local_account().unwrap().unwrap();
            let authority = approver.current_manifest_authority(account_id).unwrap();
            let operation_id = authority
                .governance()
                .reduction()
                .devices
                .iter()
                .find(|device| device.device_id == authorized.device_id())
                .unwrap()
                .generations
                .last()
                .unwrap()
                .selected_authorization_id
                .unwrap();
            (authorized.device_id(), operation_id)
        };
        assert_eq!(joined_device, qr.offer.initiator_device_id);

        // The crash: the bootstrap that carries the device's credentials is never sent.
        node.shutdown().await;
        crash(approver);

        let approver = reopen(approver_directory.path()).await;
        // The root approval survived, but no machine installed and activated it: the device
        // list shows it pending.
        let projection = approver
            .project_ready_account(account_id, wall_ms())
            .unwrap();
        assert!(projection.devices.devices.iter().any(|device| {
            device.device_id == joined_device && device.status == DeviceAuthorityStatus::Pending
        }));
        let authority = approver.current_manifest_authority(account_id).unwrap();
        let device = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == joined_device)
            .expect("durable pending device");
        assert_eq!(device.generations.len(), 1);
        let generation = &device.generations[0];
        assert_eq!(
            generation.device_generation,
            qr.offer.proposed_device_generation
        );
        assert_eq!(
            generation.selected_authorization_id,
            Some(authorization_operation_id)
        );
        assert!(generation.pending);
        assert!(!generation.active);
        assert_eq!(generation.activation_id, None);
        let authorization = generation
            .authorization
            .as_ref()
            .expect("selected root authorization");
        assert_eq!(
            authorization.signing_public_key,
            qr.offer.signing_public_key
        );
        assert_eq!(
            authorization.encryption_public_key,
            qr.offer.encryption_public_key
        );
        assert_eq!(
            authorization.iroh_endpoint_id,
            qr.offer.initiator_endpoint_id
        );
        let operation = approver
            .store()
            .governance()
            .get(account_id, authorization_operation_id)
            .unwrap()
            .expect("durable exact authorization operation");
        assert_eq!(operation.unsigned.id_body.action_schema_version, 2);
        assert!(
            authority
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .all(|entry| entry.device_id != joined_device)
        );
        let mut supervisor =
            AccountNetworkSupervisor::start(Arc::clone(&approver), EndpointMode::LocalOnly)
                .await
                .unwrap();

        // The code was consumed by the durable approval: entering it again is refused, and the
        // joiner finishes the same session through pairing recovery instead.
        assert!(matches!(
            supervisor.approve_pairing_for_test(&qr).await,
            Err(crate::AccountPairingApprovalError::Approval(error))
                if matches!(*error, crate::PairingApprovalError::CodeAlreadyUsed)
        ));

        // The joiner finishes the same session and becomes that device.
        let joined = tokio::time::timeout(Duration::from_secs(60), joiner_task)
            .await
            .expect("the joiner finishes its pairing once the approver is back")
            .unwrap()
            .expect("the joiner holds the device the approver added");
        assert_eq!(joined.identity.account_id(), account_id);
        assert_eq!(joined.identity.device_id(), joined_device);
        // It activated itself: the device list shows it active.
        assert!(
            approver
                .project_ready_account(account_id, wall_ms())
                .unwrap()
                .devices
                .devices
                .iter()
                .any(|device| {
                    device.device_id == joined_device
                        && device.status == DeviceAuthorityStatus::Active
                })
        );

        let authority = approver.current_manifest_authority(account_id).unwrap();
        let generation = authority
            .governance()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == joined_device)
            .unwrap()
            .generations
            .last()
            .unwrap();
        assert_eq!(
            generation.selected_authorization_id,
            Some(authorization_operation_id)
        );
        assert!(generation.active);
        assert!(!generation.pending);
        let activation_id = generation.activation_id.unwrap();
        let activation = approver
            .store()
            .governance()
            .get(account_id, activation_id)
            .unwrap()
            .unwrap();
        let payload = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceActivatedPayload,
        >(activation.unsigned.id_body.action_payload.as_slice())
        .unwrap();
        let installed = joiner
            .store()
            .pairing_bootstraps()
            .get(account_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            installed.bundle.authorization_operation_id,
            authorization_operation_id
        );
        assert_eq!(
            payload.bootstrap_hash,
            hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&installed.bundle).unwrap()
        );
        assert_eq!(
            joiner
                .store()
                .governance()
                .get(account_id, activation_id)
                .unwrap(),
            Some(activation)
        );
        assert_eq!(
            approver
                .prepared_local_hub_card(wall_ms())
                .unwrap()
                .unwrap()
                .card()
                .unsigned
                .manifest_id,
            authority.manifest().manifest_id
        );

        // One new device, held by the joiner: no second one, no ghost.
        let devices = approver.devices().list().unwrap();
        assert_eq!(devices.devices.len(), 2, "{:?}", devices.devices);
        assert!(
            devices
                .devices
                .iter()
                .all(|device| device.status == DeviceAuthorityStatus::Active)
        );
        assert!(
            devices
                .devices
                .iter()
                .any(|device| !device.is_local && device.device_id == joined_device)
        );

        supervisor.shutdown().await.unwrap();
        mailbox.close().await;
    })
    .await
    .expect("an approver crash mid-approval must not hang the pairing");
}
