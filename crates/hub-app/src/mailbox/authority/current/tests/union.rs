//! Multi-device publication never overwrites governance it has not first unioned locally.
use super::scripted::Host;
use super::*;
use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, IrohEndpointId},
    mailbox::records::RecordKind,
};
pub(super) fn install(app: &HubApp, account: AccountId, operation: GovernanceEnvelope) {
    let mut operations = app
        .current_manifest_authority(account)
        .unwrap()
        .operations()
        .to_vec();
    operations.push(operation);
    let incoming = hub_viewbase::ValidatedMailboxAuthority::validate(account, operations).unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(account, incoming)
        .unwrap();
    let closure = hub_viewbase::ValidatedGovernanceClosure::validate(
        account,
        prepared.authority().operations().iter().cloned(),
    )
    .unwrap();
    app.store()
        .merge_pairing_governance(closure.validated_manifest(), prepared)
        .unwrap();
}
pub(super) async fn hashes(app: &HubApp, node: &LocalDeviceNode) -> Vec<[u8; 32]> {
    let resources = app
        .mailbox_resources
        .get(node.identity().account_id())
        .unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        node.identity().account_id(),
        app.shared_store(),
        node.shared_signing_device(),
        app.mailbox_catalog().unwrap(),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    let mut hashes = Vec::new();
    for route in locator(app).decode().unwrap().routes.as_slice() {
        let service = route.decode().unwrap().store.decode().unwrap().store_id;
        let connection = connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                node.endpoint(),
                service,
                None,
                hub_core::time::unix_now_ms_saturating(),
                &mut OsEntropy,
            )
            .await
            .unwrap();
        hashes.push(
            connection
                .owned_record(&mut opportunity, RecordKind::ACCOUNT_AUTHORITY, None, 0)
                .await
                .unwrap()
                .head
                .decode()
                .unwrap()
                .plaintext_hash,
        );
    }
    hashes
}
async fn case(fork: bool) {
    let host = Host::pair().await;
    let (_directory, root_app, root_node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&root_app, &password).await;
    settle(&root_app, &root_node).await;
    host.configure(&sibling);
    let node = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(node.endpoint());
    settle(&sibling, &node).await;
    let account = root_node.identity().account_id();
    let base = root_app.current_manifest_authority(account).unwrap();
    let root = root_app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &password,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    let branch = |marker| {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        root.root()
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker; 32]),
                GovernanceRefs::new(
                    base.manifest()
                        .id_body
                        .governance_heads
                        .clone()
                        .into_inner(),
                )
                .unwrap(),
                base.operations()
                    .iter()
                    .map(|op| op.unsigned.id_body.logical_height)
                    .max()
                    .unwrap()
                    + 1,
            )
            .unwrap()
    };
    let x = branch(211);
    install(&root_app, account, x.clone());
    if fork {
        install(&sibling, account, branch(212));
    }
    assert_eq!(turn(&root_app, &root_node).await.published, 2);
    let before = hashes(&root_app, &root_node).await;
    host.script.lock().unwrap().puts.clear();
    let merged = turn(&sibling, &node).await;
    assert!(merged.authority_changed);
    assert_eq!(merged.authority_pages, 0);
    assert!(host.script.lock().unwrap().puts.is_empty());
    assert_eq!(hashes(&root_app, &root_node).await, before);
    let mailbox = sibling
        .store()
        .mailbox()
        .load_control_authority(account, account)
        .unwrap()
        .unwrap();
    let governance = sibling.current_manifest_authority(account).unwrap();
    assert!(mailbox.operations().contains(&x));
    assert!(governance.operations().contains(&x));
    assert_eq!(
        mailbox.governance_heads(),
        governance.manifest().id_body.governance_heads.as_slice()
    );
    assert_eq!(turn(&sibling, &node).await.published, 2);
    let after = hashes(&sibling, &node).await;
    let merged = turn(&root_app, &root_node).await;
    if fork {
        assert!(merged.authority_changed);
        assert_eq!(merged.authority_pages, 0);
        assert_eq!(hashes(&sibling, &node).await, after);
        assert_eq!(turn(&root_app, &root_node).await.authority_pages, 0);
    } else {
        assert!(!merged.authority_changed);
        assert_eq!(merged.authority_pages, 0);
    }
    for _ in 0..10 {
        assert_eq!(turn(&sibling, &node).await.authority_pages, 0);
    }
    root_app
        .mailbox_resources
        .close_from(root_node.endpoint().id());
    sibling.mailbox_resources.close_from(node.endpoint().id());
    root_node.shutdown().await;
    node.shutdown().await;
    host.shutdown().await;
}
#[tokio::test]
async fn newer_complete_authority_is_unioned_in_both_repositories_before_adoption() {
    case(false).await;
}
#[tokio::test]
async fn equal_generation_forks_union_both_repositories_before_publishing_the_superset() {
    case(true).await;
}

#[tokio::test]
async fn a_local_root_governance_commit_refreshes_mailbox_indexes_before_publication() {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let base = app.current_manifest_authority(account).unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    let extra = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let operation = root
        .root()
        .authorize_device(
            &extra,
            IrohEndpointId::from_bytes([246; 32]),
            GovernanceRefs::new(
                base.manifest()
                    .id_body
                    .governance_heads
                    .clone()
                    .into_inner(),
            )
            .unwrap(),
            1,
        )
        .unwrap();
    let mut operations = base.operations().to_vec();
    operations.push(operation.clone());
    let closure = hub_viewbase::ValidatedGovernanceClosure::validate(account, operations).unwrap();
    app.store()
        .merge_governance_with_manifest(closure.operations(), closure.validated_manifest())
        .unwrap();
    assert!(
        !app.store()
            .mailbox()
            .load_control_authority(account, account)
            .unwrap()
            .unwrap()
            .operations()
            .contains(&operation)
    );
    assert_eq!(turn(&app, &node).await.published, 2);
    assert!(
        app.store()
            .mailbox()
            .load_control_authority(account, account)
            .unwrap()
            .unwrap()
            .operations()
            .contains(&operation)
    );
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
