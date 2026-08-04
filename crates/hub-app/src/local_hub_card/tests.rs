use hub_core::{
    governance::{DeviceAuthorizedPayload, GovernanceRefs},
    ids::{IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    pairing_bootstrap::PairingBootstrapAccountRoute,
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};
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
async fn preparation_is_durable_idempotent_and_preserves_code_across_route_change() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-hub-card-test");
    assert!(matches!(
        app.import_account(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox_a = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[71; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_a = DefaultMailboxRoute::from_endpoint_addr(mailbox_a.addr()).unwrap();

    let first = node
        .prepare_local_hub_card_with_entropy(&app, &route_a, 10, &mut PatternEntropy(81))
        .unwrap();
    let retry = node
        .prepare_local_hub_card_with_entropy(&app, &route_a, 11, &mut PatternEntropy(91))
        .unwrap();
    assert_eq!(retry.card(), first.card());
    assert_eq!(retry.friend_code(), first.friend_code());
    assert_eq!(first.card().unsigned.rotation_epoch, 1);
    assert!(!format!("{first:?}").contains(&first.friend_code().encode()));

    let mailbox_b = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[72; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_b = DefaultMailboxRoute::from_endpoint_addr(mailbox_b.addr()).unwrap();
    let preferred = app.preferred_local_mailbox_route(&route_b).unwrap();
    assert_eq!(preferred.endpoint_id, route_a.endpoint_id);
    assert_eq!(preferred.direct_addresses, route_a.direct_addresses);
    assert_eq!(preferred.relay_urls, route_a.relay_urls);

    let migrated = node
        .prepare_local_hub_card_with_entropy(&app, &route_b, 12, &mut PatternEntropy(101))
        .unwrap();
    assert_eq!(migrated.card().unsigned.rotation_epoch, 2);
    assert_eq!(migrated.friend_code(), first.friend_code());

    mailbox_a.close().await;
    mailbox_b.close().await;
    node.shutdown().await;
}

#[tokio::test]
async fn preferred_route_rejects_historical_card_after_manifest_advance() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("historical-local-hub-card-test");
    let initialized = app
        .import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
        .into_account();
    let account_id = initialized.identity().account_id();
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox_a = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[73; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_a = DefaultMailboxRoute::from_endpoint_addr(mailbox_a.addr()).unwrap();
    let card = node
        .prepare_local_hub_card_with_entropy(&app, &route_a, 10, &mut PatternEntropy(111))
        .unwrap();

    let sibling = DeviceKeyBundle::generate(1, &mut PatternEntropy(121)).unwrap();
    let binding = sibling
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: sibling.device_id(),
            device_generation: sibling.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([74; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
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
                version: WireVersion::new(),
                device_id: sibling.device_id(),
                device_generation: sibling.generation(),
                signing_public_key: sibling.signing_key().public_key(),
                encryption_public_key: sibling.encryption_key().public_key(),
                initial_transport_binding: binding,
                mailbox_inbox_id: current.reduction().mailbox_inbox_id.unwrap(),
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
    let mailbox_b = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[75; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route_b = DefaultMailboxRoute::from_endpoint_addr(mailbox_b.addr()).unwrap();
    let preferred = app.preferred_local_mailbox_route(&route_b).unwrap();
    assert_eq!(preferred.endpoint_id, route_b.endpoint_id);
    assert_eq!(preferred.direct_addresses, route_b.direct_addresses);
    assert_eq!(preferred.relay_urls, route_b.relay_urls);

    mailbox_a.close().await;
    mailbox_b.close().await;
    node.shutdown().await;
}

#[tokio::test]
async fn preferred_route_uses_exact_ready_pairing_route_when_local_card_is_stale() {
    let fallback_mailbox = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[76; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let fallback = DefaultMailboxRoute::from_endpoint_addr(fallback_mailbox.addr()).unwrap();
    let pairing_mailbox = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[77; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let pairing = DefaultMailboxRoute::from_endpoint_addr(pairing_mailbox.addr()).unwrap();
    let account_route = PairingBootstrapAccountRoute {
        rotation_epoch: 1,
        mailbox_service_endpoint_id: pairing.endpoint_id,
        mailbox_service_direct_addresses: pairing.direct_addresses.clone(),
        mailbox_service_relay_urls: pairing.relay_urls.clone(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([78; 32]),
        friend_submission_secret: FriendSubmissionSecret::from_bytes([79; 16]),
    };

    let preferred = preferred_mailbox_route(None, Some(&account_route), &fallback).unwrap();

    assert_eq!(preferred.endpoint_id, pairing.endpoint_id);
    assert_eq!(preferred.direct_addresses, pairing.direct_addresses);
    assert_eq!(preferred.relay_urls, pairing.relay_urls);
    fallback_mailbox.close().await;
    pairing_mailbox.close().await;
}

#[tokio::test]
async fn refreshed_binding_is_not_persisted_before_atomic_route_install() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("local-hub-card-atomic-test");
    assert!(matches!(
        app.import_account(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let first_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[75; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let first = first_node
        .prepare_local_hub_card_with_entropy(&app, &route, 10, &mut PatternEntropy(121))
        .unwrap();
    let selector = hub_store::TransportBindingSelector {
        account_id: first_node.identity().account_id(),
        device_id: first_node.identity().device_id(),
        device_generation: first_node.identity().device_generation(),
    };
    let selected_before = app
        .store()
        .transport_bindings()
        .get(selector)
        .unwrap()
        .unwrap();
    let second_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let candidate = app
        .prepare_local_transport_binding(
            second_node.identity(),
            second_node.endpoint(),
            second_node.signing_device(),
        )
        .unwrap();
    assert!(
        candidate.unsigned.addressing_generation > selected_before.unsigned.addressing_generation
    );
    assert_eq!(
        app.store()
            .transport_bindings()
            .get(selector)
            .unwrap()
            .unwrap(),
        selected_before
    );
    app.project_ready_account(selector.account_id, 11).unwrap();

    let refreshed = second_node
        .prepare_local_hub_card_with_entropy(&app, &route, 11, &mut PatternEntropy(131))
        .unwrap();
    assert_eq!(refreshed.card().unsigned.transport_binding, candidate);
    assert_eq!(
        app.store()
            .transport_bindings()
            .get(selector)
            .unwrap()
            .unwrap(),
        candidate
    );
    assert_eq!(
        app.store()
            .hub_cards()
            .local_route_card(selector.account_id)
            .unwrap()
            .unwrap(),
        refreshed.card().clone()
    );
    assert_eq!(refreshed.friend_code(), first.friend_code());

    let third_node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let restarted = third_node
        .refresh_local_hub_card_transport(&app, 12)
        .unwrap()
        .unwrap();
    app.project_ready_account(selector.account_id, 12).unwrap();
    assert_eq!(
        app.store()
            .transport_bindings()
            .get(selector)
            .unwrap()
            .unwrap(),
        restarted.card().unsigned.transport_binding
    );

    mailbox.close().await;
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
        app.import_account(MNEMONIC, InitialVaultProtector::Password(&password))
            .unwrap(),
        AccountInitializationOutcome::Ready(_)
    ));
    let node = app
        .unlock_local_device_password(&password, 1)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let mailbox = EndpointConfig::new(
        IrohSecretKey::from_bytes(&[73; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
    let inline = node
        .prepare_local_hub_card_with_entropy(&app, &route, 10, &mut PatternEntropy(111))
        .unwrap();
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

    mailbox.close().await;
    node.shutdown().await;
}
