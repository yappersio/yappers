//! Live card authority and atomic route installation survive mailbox field removal.
use hub_core::{
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::IrohEndpointId,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_net::EndpointMode;
use hub_store::VaultKey;
use hub_viewbase::ManifestCatalog;

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[tokio::test]
async fn live_card_preparation_is_durable_idempotent_and_does_not_fabricate_a_code() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-hub-card-test");
    app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let first = node.prepare_local_hub_card(&app, 10).unwrap();
    let retry = node.prepare_local_hub_card(&app, 11).unwrap();
    assert_eq!(retry.card(), first.card());
    assert_eq!(first.card().unsigned.rotation_epoch, 1);
    assert_eq!(
        app.store()
            .hub_cards()
            .local_route_card(node.identity().account_id())
            .unwrap()
            .as_ref(),
        Some(first.card())
    );
    assert!(
        app.short_codes()
            .current_permanent_friend_code()
            .unwrap()
            .is_none()
    );
    node.shutdown().await;
}

#[tokio::test]
async fn a_live_card_requires_exact_current_governance_after_manifest_advance() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("historical-local-hub-card-test");
    let initialized = app
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account();
    let account_id = initialized.identity().account_id();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = node.prepare_local_hub_card(&app, 10).unwrap();

    let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(121)).unwrap();
    let loaded = load_governance(app.store(), account_id).unwrap();
    let current = validate_complete_governance(account_id, &loaded.operations).unwrap();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            &password,
            1,
        )
        .unwrap();
    let authorization = root
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: sibling.device_id(),
                device_generation: sibling.generation(),
                signing_public_key: sibling.signing_key().public_key(),
                encryption_public_key: sibling.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([74; 32]),
            },
            GovernanceRefs::new(loaded.frontier.clone()).unwrap(),
            1,
        )
        .unwrap();
    root.lock();
    let mut operations = loaded.operations.clone();
    operations.push(authorization.clone());
    let advanced = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = advanced.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            &loaded.frontier,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();

    assert!(matches!(
        app.store().hub_cards().local_route_card(account_id),
        Err(HubCardStoreError::AuthorityMismatch)
    ));
    assert_eq!(
        app.store()
            .hub_cards()
            .local_route_for_authority_refresh(account_id)
            .unwrap(),
        Some(card.card().clone())
    );

    node.shutdown().await;
}

#[tokio::test]
async fn refreshed_device_route_is_not_persisted_before_atomic_hub_card_install() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-hub-card-atomic-test");
    assert!(matches!(
        app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let first_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let first = first_node.prepare_local_hub_card(&app, 10).unwrap();
    let selector = hub_store::DeviceRouteSelector {
        account_id: first_node.identity().account_id(),
        device_id: first_node.identity().device_id(),
        device_generation: first_node.identity().device_generation(),
    };
    let selected_before = app
        .store()
        .device_routes()
        .state(selector)
        .unwrap()
        .unwrap()
        .selected_envelope()
        .cloned()
        .unwrap();
    let second_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let candidate = app
        .prepare_local_device_route_through(
            second_node.identity(),
            second_node.endpoint(),
            second_node.signing_device(),
            11,
            12,
        )
        .unwrap();
    assert!(candidate.unsigned.route_generation > selected_before.unsigned.route_generation);
    assert_eq!(
        app.store()
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .selected_envelope(),
        Some(&selected_before)
    );
    app.project_ready_account(selector.account_id, 11).unwrap();

    let refreshed = second_node.prepare_local_hub_card(&app, 11).unwrap();
    assert_eq!(refreshed.card().unsigned.route.as_ref(), Some(&candidate));
    assert_eq!(
        app.store()
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .selected_envelope(),
        Some(&candidate)
    );
    assert_eq!(
        app.store()
            .hub_cards()
            .local_route_card(selector.account_id)
            .unwrap()
            .unwrap(),
        refreshed.card().clone()
    );
    assert_eq!(
        refreshed.card().unsigned.rotation_epoch,
        first.card().unsigned.rotation_epoch
    );

    let third_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let restarted = third_node
        .refresh_local_hub_card_route(&app, 12)
        .unwrap()
        .unwrap();
    app.project_ready_account(selector.account_id, 12).unwrap();
    assert_eq!(
        app.store()
            .device_routes()
            .state(selector)
            .unwrap()
            .unwrap()
            .selected_envelope(),
        restarted.card().unsigned.route.as_ref()
    );

    first_node.shutdown().await;
    second_node.shutdown().await;
    third_node.shutdown().await;
}

#[tokio::test]
async fn proofless_local_card_builds_bounded_resolver_governance_pages() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("proofless-resolver-pages-test");
    assert!(matches!(
        app.create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let inline = node.prepare_local_hub_card(&app, 10).unwrap();
    let proofless = node
        .signing_device()
        .sign_hub_card(hub_core::hub_card::HubCardUnsigned {
            inline_manifest_proof: None,
            ..inline.card().unsigned.clone()
        })
        .unwrap();

    let (intent, pages) = resolver_update_authority(
        &app,
        node.identity().account_id(),
        &proofless,
        hub_core::ids::MailboxRequestId::from_bytes([74; 16]),
    )
    .unwrap();
    let MailboxResolverAuthority::PagedClosure {
        evidence_set_hash,
        operation_count,
        aggregate_closure_byte_count,
        target_governance_heads,
    } = intent.authority
    else {
        panic!("proofless card must use paged resolver authority");
    };
    assert_eq!(operation_count as usize, pages[0].envelopes.len());
    assert_eq!(pages.len(), 1);
    assert!(pages[0].complete);
    assert_eq!(pages[0].evidence_set_hash, evidence_set_hash);
    assert_eq!(
        pages[0].aggregate_closure_byte_count,
        aggregate_closure_byte_count
    );
    assert_eq!(pages[0].target_governance_heads, target_governance_heads);

    node.shutdown().await;
}
