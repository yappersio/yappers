#[path = "../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
use seeded_fresh_account::SeededFreshAccountFixture;

use std::time::{SystemTime, UNIX_EPOCH};

use hub_app::{HubApp, InitialVaultProtector};
use hub_core::{
    codec::decode_canonical_body,
    governance::GovernanceRefs,
    ids::{IrohEndpointId, MailboxRequestId},
    mailbox::MailboxResolveRequest,
    manifest::ManifestGovernanceProof,
    wire::MailboxOutcome,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, OsEntropy, VaultPassword};
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{EndpointMode, MailboxClient};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn local_account_publishes_and_reuses_resolvable_hub_card() {
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let account_directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(account_directory.path())).unwrap();
    let password = VaultPassword::new("published-hub-card-test");
    app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let now_ms = current_time_ms();
    let prepared = node.prepare_local_hub_card(&app, &route, now_ms).unwrap();
    let published = node
        .publish_local_hub_card(&app, &route, &prepared, now_ms)
        .await
        .unwrap();
    assert_eq!(published.prepared().card(), prepared.card());

    let retry = node
        .prepare_local_hub_card(&app, &route, now_ms + 1)
        .unwrap();
    assert_eq!(retry.card(), prepared.card());
    node.publish_local_hub_card(&app, &route, &retry, now_ms + 1)
        .await
        .unwrap();

    let resolved = MailboxClient::new()
        .resolve(
            node.endpoint(),
            route.destination(),
            MailboxRequestId::from_bytes([61; 16]),
            &MailboxResolveRequest::any_current(prepared.friend_code().secret()),
        )
        .await
        .unwrap();
    assert_eq!(resolved.response.outcome, MailboxOutcome::FOUND);
    assert_eq!(resolved.card.as_deref(), Some(prepared.card()));

    node.shutdown().await;
    mailbox.shutdown().await.unwrap();
}

#[tokio::test]
async fn large_account_publishes_and_resolves_proofless_hub_card() {
    let mailbox_directory = tempfile::tempdir().unwrap();
    let mailbox = MailboxService::start(
        MailboxServiceConfig::load_or_create(
            Some(mailbox_directory.path()),
            EndpointMode::LocalOnly,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    let account_directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(account_directory.path())).unwrap();
    let password = VaultPassword::new("proofless-published-hub-card-test");
    app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    grow_governance_past_inline_limit(&app);
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let route = hub_app::DefaultMailboxRoute::from_endpoint_addr(mailbox.endpoint_addr()).unwrap();
    let now_ms = current_time_ms();
    let prepared = node.prepare_local_hub_card(&app, &route, now_ms).unwrap();
    assert!(prepared.card().unsigned.inline_manifest_proof.is_none());
    node.publish_local_hub_card(&app, &route, &prepared, now_ms)
        .await
        .unwrap();

    let resolved = MailboxClient::new()
        .resolve(
            node.endpoint(),
            route.destination(),
            MailboxRequestId::from_bytes([62; 16]),
            &MailboxResolveRequest::any_current(prepared.friend_code().secret()),
        )
        .await
        .unwrap();
    assert_eq!(resolved.response.outcome, MailboxOutcome::FOUND);
    assert!(resolved.response.manifest_proof.is_none());
    assert_eq!(resolved.card.as_deref(), Some(prepared.card()));

    node.shutdown().await;
    mailbox.shutdown().await.unwrap();
}

fn grow_governance_past_inline_limit(app: &HubApp) {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let mailbox_inbox_id = app
        .store()
        .account_views()
        .load_current_checkpoint(account_id)
        .unwrap()
        .unwrap()
        .snapshot
        .id_body
        .manifest
        .id_body
        .mailbox_inbox_id;
    let proof = app.current_manifest_proof(account_id).unwrap();
    let mut operations = decode_canonical_body::<ManifestGovernanceProof>(proof.as_slice())
        .unwrap()
        .governance_operations
        .as_slice()
        .to_vec();
    let mut frontier = app.store().governance().frontier(account_id).unwrap();
    let mut logical_height = 1_u64;
    let mut entropy = OsEntropy;
    for marker in 0_u16..256 {
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        // Manifest shape rejects the zero EndpointId, so no marker may wrap to it.
        let mut endpoint_bytes = [80; 32];
        endpoint_bytes[..2].copy_from_slice(&marker.to_le_bytes());
        let endpoint_id = IrohEndpointId::from_bytes(endpoint_bytes);
        let authorize = root
            .authorize_device(
                &device,
                endpoint_id,
                mailbox_inbox_id,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                logical_height,
            )
            .unwrap();
        frontier = app
            .store()
            .governance()
            .append(&authorize, &frontier)
            .unwrap();
        operations.push(authorize);
        logical_height += 1;
        let revoke = root
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                logical_height,
            )
            .unwrap();
        frontier = app.store().governance().append(&revoke, &frontier).unwrap();
        operations.push(revoke);
        logical_height += 1;
    }
    // Installing the local HubCard requires the grown manifest to be trusted as well.
    let manifest = validate_complete_governance(account_id, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest_id)
        .unwrap();
    app.rebuild_current_account_authority(account_id).unwrap();
}

fn current_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}
