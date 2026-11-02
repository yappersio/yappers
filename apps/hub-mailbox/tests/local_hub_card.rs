//! Large complete governance remains retrievable without putting it inside a friend code or live card.
#[path = "../../../crates/hub-app/src/service_test_support.rs"]
mod service;
use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultPassword, VaultRecordKind};
use service::{ACCOUNT_PASSWORD, CurrentService};

#[tokio::test]
async fn large_account_publishes_and_resolves_proofless_current_hub_card() {
    let service = CurrentService::new(None).await;
    let (_owner_directory, owner, node) = service.account().await;
    let (_resolver_directory, resolver, receiver) = service.account().await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let root = owner
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    let mut operations = owner
        .current_manifest_authority(account)
        .unwrap()
        .operations()
        .to_vec();
    let mut frontier = owner.store().governance().frontier(account).unwrap();
    for index in 0..64_u8 {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let authorize = root
            .root()
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([index + 1; 32]),
                GovernanceRefs::new(frontier.clone()).unwrap(),
                u64::from(index) * 2 + 1,
            )
            .unwrap();
        frontier = owner
            .store()
            .governance()
            .append(&authorize, &frontier)
            .unwrap();
        operations.push(authorize);
        let revoke = root
            .root()
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                u64::from(index) * 2 + 2,
            )
            .unwrap();
        frontier = owner
            .store()
            .governance()
            .append(&revoke, &frontier)
            .unwrap();
        operations.push(revoke);
    }
    let authority =
        hub_viewbase::ValidatedMailboxAuthority::validate(account, operations.clone()).unwrap();
    let complete = hub_viewbase::validate_complete_governance(account, &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest.manifest(), &operations)
        .unwrap();
    owner
        .persist_validated_manifest(&catalog, manifest.manifest().manifest_id)
        .unwrap();
    owner.rebuild_current_account_authority(account).unwrap();
    let prepared = owner
        .store()
        .mailbox()
        .prepare_control_authority(account, authority)
        .unwrap();
    owner
        .store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    owner.rebuild_account_view(account).unwrap();
    let card = node.prepare_local_hub_card(&owner, now).unwrap();
    assert!(card.card().unsigned.inline_manifest_proof.is_none());
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while node
            .publish_local_hub_card(&owner, &card, hub_core::time::unix_now_ms_saturating())
            .await
            .is_err()
        {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("large authority and recovery pages complete over bounded turns");
    let invite = owner
        .current_friend_invite(node.shared_signing_device().as_ref(), "Large account")
        .unwrap();
    let imported = hub_app::import_friend_invite_on_endpoint(
        &resolver,
        receiver.endpoint(),
        receiver.identity().account_id(),
        &invite,
    )
    .await
    .unwrap();
    assert_eq!(
        imported.imported().card().unsigned.manifest_id,
        card.card().unsigned.manifest_id
    );
    assert!(
        imported
            .imported()
            .card()
            .unsigned
            .inline_manifest_proof
            .is_none()
    );
    node.shutdown().await;
    receiver.shutdown().await;
    service.shutdown().await;
}
