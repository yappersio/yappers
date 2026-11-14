//! Retry fixtures author on a real paired device with its own vault and document catch-up.
#![deny(missing_docs, warnings)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "pairing_match.rs"]
mod pairing_match;

use hub_app::HubApp;
use hub_app::{DeviceCatalogIngress, PeerGovernanceIngress, PendingDevicePairing};
use hub_crypto::{DeviceKeyBundle, VaultPassword, VaultRecordKind};
use hub_net::{
    DeviceCatalogHandler, EndpointMode, HubProtocol, HubRouterBuilder, PairingClient,
    PeerGovernanceHandler,
};
use hub_store::{VaultKey, mailbox::test_support::Entropy};
use std::sync::Arc;

/// Completes device-only pairing and returns its durable database and actual device keys.
pub(super) async fn join(
    owner: &Arc<HubApp>,
    password: &VaultPassword,
) -> (tempfile::TempDir, Arc<HubApp>, Arc<DeviceKeyBundle>) {
    tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.configure_mailbox_catalog(owner.mailbox_catalog().unwrap().as_ref().clone())
            .unwrap();
        let pending = PendingDevicePairing::start(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = hub_core::pairing_code::decode_pairing_qr(pending.pairing_code()).unwrap();
        let joined = tokio::spawn(pairing_match::complete_matching(pending));
        let now = hub_core::time::unix_now_ms_saturating();
        let node = owner
            .unlock_local_device_password(password, now)
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let (bootstrap, destination) = authorize(owner, &node, &qr, password, now).await;
        let authority = owner
            .current_manifest_authority(node.identity().account_id())
            .unwrap();
        let router = serve(owner, &node, authority.manifest());
        let approval = owner.pairing_approval();
        approval
            .send_bootstrap(
                node.endpoint(),
                destination,
                &qr.session_secret,
                &bootstrap,
                &mut Entropy(221),
            )
            .await
            .unwrap();
        let report = joined.await.unwrap().unwrap();
        assert_eq!(report.identity.kind(), hub_store::LocalIdentityKind::Paired);
        assert!(!app.has_local_root(report.identity.account_id()).unwrap());
        let keys = app
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .into_shared_signing_device();
        router.shutdown().await.unwrap();
        node.shutdown().await;
        (directory, app, keys)
    })
    .await
    .expect("real paired history fixture completes within its finite session")
}

/// A locally verified comparison for fixtures that drive C1 and C2 without a person.
fn confirmed_comparison(
    transcript: &hub_core::pairing::PairingPreAuthorizationTranscript,
) -> hub_app::ConfirmedPairingComparison {
    use hub_core::{
        pairing::{
            PairingComparisonCommit, PairingComparisonConfirm, derive_pairing_transcript_digest,
        },
        wire::{PairingComparisonCommitment, PairingConfirmationRole, PairingNonce, WireVersion},
    };
    let digest = derive_pairing_transcript_digest(transcript).unwrap();
    let approver_nonce = PairingNonce::from_bytes([0x61; 32]);
    let initiator_nonce = PairingNonce::from_bytes([0x62; 32]);
    let commit = PairingComparisonCommit {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: digest,
        commitment: PairingComparisonCommitment::from_bytes([0; 32]),
        approver_profile: None,
        ext: Default::default(),
    };
    let commitment = hub_crypto::pairing::pairing_comparison_commitment(
        transcript.offer.session_id,
        digest,
        approver_nonce,
    );
    let mut commit = commit;
    commit.commitment = commitment;
    let exporter = hub_crypto::PairingExporterSecret::try_from_bytes([0x63; 32]).unwrap();
    let secret = hub_crypto::pairing::derive_pairing_comparison(
        &exporter,
        transcript,
        &commit,
        &initiator_nonce,
        &approver_nonce,
    )
    .unwrap();
    let tag = secret
        .confirmation(PairingConfirmationRole::INITIATOR, transcript)
        .unwrap();
    let confirm = PairingComparisonConfirm {
        version: WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: digest,
        role: PairingConfirmationRole::INITIATOR,
        tag,
        ext: Default::default(),
    };
    hub_app::ConfirmedPairingComparison::verify(&secret, transcript, &confirm).unwrap()
}

async fn authorize(
    owner: &HubApp,
    node: &hub_app::LocalDeviceNode,
    qr: &hub_core::pairing::PairingQrPayload,
    password: &VaultPassword,
    now: u64,
) -> (
    hub_app::PreparedPairingBootstrapDelivery,
    hub_net::IrohEndpointAddr,
) {
    let prepared = owner
        .prepare_pairing_transcript(node, qr, now, &mut Entropy(201))
        .unwrap();
    let transcript = prepared.transcript().clone();
    let destination = prepared.destination();
    let approver = node.shared_signing_device();
    PairingClient::new()
        .confirm_with_authority_pages(
            node.endpoint(),
            destination.clone(),
            &transcript,
            prepared.authority_pages(),
            &qr.session_secret,
            approver.encryption_key(),
            &mut Entropy(211),
        )
        .await
        .unwrap();
    let approval = owner.pairing_approval();
    let received = approval
        .request_authorization(
            confirmed_comparison(&transcript),
            node.endpoint(),
            destination.clone(),
            transcript,
        )
        .await
        .unwrap();
    let prepared = approval.prepare_root_authorization(received).unwrap();
    let root = owner
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(node.identity().account_id(), VaultRecordKind::Root),
            password,
            now,
        )
        .unwrap();
    let authorized = approval.authorize_with_root(root, prepared).unwrap().0;
    let bootstrap = approval
        .prepare_bootstrap(node.shared_signing_device(), &authorized)
        .unwrap();
    (bootstrap, destination)
}

fn serve(
    owner: &Arc<HubApp>,
    node: &hub_app::LocalDeviceNode,
    manifest: &hub_core::manifest::DeviceManifest,
) -> hub_net::HubRouter {
    HubRouterBuilder::new(node.endpoint().clone())
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(
                DeviceCatalogIngress::new_with_manifest(
                    Arc::clone(owner),
                    node.shared_signing_device(),
                    manifest.clone(),
                )
                .unwrap(),
            ),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::PeerGovernance,
            PeerGovernanceHandler::new(
                PeerGovernanceIngress::new_with_manifest(
                    Arc::clone(owner),
                    node.shared_signing_device(),
                    manifest.clone(),
                )
                .unwrap(),
            ),
        )
        .unwrap()
        .accept_handler(
            HubProtocol::DeviceSync,
            hub_app::sync::DeviceSyncHandler::new(
                Arc::clone(owner),
                node.shared_signing_device(),
                hub_app::sync::DeviceSyncRuntimeConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap()
}
