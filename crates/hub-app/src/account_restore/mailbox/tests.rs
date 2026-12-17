//! Real recovery exceeds twelve old download turns and still completes in one progressing gather.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use super::*;
use crate::{
    LocalDeviceNode,
    mailbox::{
        connections::AccountMailboxConnections,
        restore::{RecoveryPublication, prepare_recovery_publication},
    },
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        records::{RecordKind, RecoveryContactState, RecoveryContactSummary, RecoveryMetadata},
        requests::RecordPut,
        service::CatalogEntry,
    },
    wire::Ed25519Signature,
};
use hub_crypto::{EntropySource, OsEntropy, VaultPassword, mailbox::PersistentDomain};
use hub_net::mailbox_catalog::MailboxCatalog;
use hub_net::mailbox_probe::StorePin;
use hub_store::mailbox::test_support::owner_service;

/// A user-approved catalog of four mailbox stores, each with a real service signature.
pub(in crate::account_restore) fn four_store_catalog() -> MailboxCatalog {
    let service = owner_service();
    let sources = (1..=4_u8)
        .map(|index| {
            let store_id = StoreId::from_bytes([index; 16]);
            let mut entry = CatalogEntry {
                service_key: service.public_key().into_bytes(),
                store_id,
                endpoints: BoundedVec::new(vec![
                    *hub_net::IrohSecretKey::from_bytes(&[92; 32])
                        .public()
                        .as_bytes(),
                ])
                .unwrap(),
                trusted_relays: BoundedVec::new(Vec::new()).unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            };
            entry.signature = service
                .sign_persistent(
                    PersistentDomain::Catalog,
                    &[],
                    &entry.unsigned_bytes().unwrap(),
                )
                .unwrap();
            (
                StorePin::configured(store_id, service.public_key()),
                CanonicalBytes::from_value(&entry).unwrap(),
            )
        })
        .collect();
    MailboxCatalog::from_configuration(sources).unwrap().catalog
}

/// Review 2026-11-24: a catalog larger than three is ambiguous, so the stores the account's
/// records name are gathered instead of the first three in catalog order. The named store here
/// is last in the catalog, so the old rule would have skipped it.
#[tokio::test]
async fn a_large_catalog_prefers_the_store_the_accounts_records_name() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
    let named = StoreId::from_bytes([4; 16]);
    app.configure_mailbox_providers(four_store_catalog(), vec![named])
        .unwrap();
    let account = AccountId::from_bytes([0x51; 32]);
    assert_eq!(
        source_ids(&app, account).await.unwrap(),
        vec![named],
        "the named mailbox wins over catalog order"
    );
}

/// Review 2026-11-24: when a larger catalog names no store, the previous `Unsupported` refusal
/// stands instead of silently taking the first three.
#[tokio::test]
async fn a_large_catalog_with_no_named_store_is_unsupported() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
    app.configure_mailbox_providers(four_store_catalog(), vec![])
        .unwrap();
    let account = AccountId::from_bytes([0x51; 32]);
    assert!(matches!(
        source_ids(&app, account).await,
        Err(AccountRestoreReason::Unsupported)
    ));
}

/// MEDIUM-2: when the account owns stores, the current receive mailbox is first even with a
/// tiny control revision, retired stores follow by control revision, and the catalog is never
/// appended. Only an account with no owned stores uses the catalog.
#[test]
fn four_owned_stores_choose_the_current_then_the_newest_three() {
    let store = |byte| StoreId::from_bytes([byte; 16]);
    assert_eq!(
        choose_owned_sources(vec![
            (store(1), None, 100),
            (store(2), Some(0), 1),
            (store(3), None, 150),
            (store(4), None, 50),
        ]),
        vec![store(2), store(3), store(1)],
        "current first, then retired stores by control revision, never the catalog"
    );
}

fn metadata(app: &crate::HubApp, account: AccountId) -> RecoveryMetadata {
    let authority = app.current_manifest_authority(account).unwrap();
    // A full friend list of summaries with long names and a future extension field spans more
    // than twelve record pages.
    let contacts = (0..16_384_u32)
        .map(|index| {
            let mut bytes = [0; 32];
            bytes
                .get_mut(..4)
                .unwrap()
                .copy_from_slice(&index.to_be_bytes());
            bytes[31] = 1;
            let row = RecoveryContactSummary {
                peer: AccountId::from_bytes(bytes),
                name: BoundedBytes::new(vec![b'n'; 128]).unwrap(),
                bootstrap: None,
                state: RecoveryContactState::PENDING,
                ext: Default::default(),
            };
            let mut encoded = encode_canonical_body(&row).unwrap();
            encoded.extend_from_slice(&[62, 2, 60]);
            encoded.extend_from_slice(&[0; 60]);
            CanonicalBytes::from_bytes_preserving_unknown(encoded).unwrap()
        })
        .collect();
    RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(
            &app.store()
                .mailbox()
                .current_sync_state(account)
                .unwrap()
                .unwrap(),
        )
        .unwrap(),
        manifest: BoundedBytes::new(encode_canonical_body(authority.manifest()).unwrap()).unwrap(),
        governance_heads: BoundedVec::new(
            authority
                .manifest()
                .id_body
                .governance_heads
                .as_slice()
                .iter()
                .map(|id| id.into_bytes())
                .collect(),
        )
        .unwrap(),
        contacts: BoundedVec::new(contacts).unwrap(),
        ext: hub_core::mailbox::records::RecoveryMetadataExtensions {
            newest_backup: Some(hub_core::account_backup::AccountBackupVersion {
                counter: 23,
                author_device_id: hub_core::ids::DeviceId::from_bytes([5; 32]),
            }),
            ..Default::default()
        },
    }
}
async fn publish(app: &Arc<crate::HubApp>, node: &LocalDeviceNode) -> u32 {
    let account = node.identity().account_id();
    let data = metadata(app, account);
    let roster = data.mailbox.decode().unwrap().rosters.as_slice()[0]
        .decode()
        .unwrap();
    let service = roster.store_id;
    let device = node.shared_signing_device();
    let slot = device
        .derive_mailbox_slot(service, roster.allocation)
        .unwrap();
    let resources = app.mailbox_resources.get(account).unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        app.shared_store(),
        Arc::clone(&device),
        Arc::clone(&catalog),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin_wait().await.unwrap();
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
    let previous = connection
        .owned_record(&mut opportunity, RecordKind::RECOVERY, None, 0)
        .await
        .unwrap()
        .head
        .decode()
        .unwrap();
    drop(opportunity);
    let ownership = app
        .store()
        .mailbox()
        .publication_authority(
            account,
            service,
            &device,
            hub_crypto::mailbox::slot_id(slot.public_key(), service).unwrap(),
            RecordKind::RECOVERY,
        )
        .unwrap();
    let authority = app.current_manifest_authority(account).unwrap();
    let governance =
        crate::mailbox::authority::current::governance_pages(authority.operations()).unwrap();
    let certificate = data.mailbox.decode().unwrap().certificates.as_slice()[0].clone();
    let prepared = prepare_recovery_publication(
        RecoveryPublication {
            ownership: &ownership,
            account,
            metadata: &data,
            governance: &governance,
            certificate,
            store: service,
            allocation: roster.allocation,
            service_pin: catalog.pin(service).unwrap().service_key(),
            record_id: [249; 32],
            revision: previous.revision + 1,
            expected_current: Some(previous.record_id),
            slot: &slot,
            recipient: hub_core::wire::X25519PublicKey::from_bytes(roster.recovery_encryption_key),
        },
        &device,
        &mut OsEntropy,
    )
    .unwrap();
    let count = prepared.head().page_count;
    assert!(count > 12);
    for (index, page) in prepared.pages().iter().enumerate() {
        let mut opportunity = resources.fetch.begin_wait().await.unwrap();
        let mut id = [0; 16];
        OsEntropy.fill(&mut id).unwrap();
        connection
            .publish_record(
                &mut opportunity,
                id,
                &RecordPut {
                    head: CanonicalBytes::from_value(prepared.head()).unwrap(),
                    page_index: index as u32,
                    page: BoundedBytes::new(page.clone()).unwrap(),
                    retire_previous_day: 0,
                    ext: Default::default(),
                },
            )
            .await
            .unwrap();
    }
    count
}
#[tokio::test]
async fn one_progressing_gather_finishes_a_real_large_record_and_reuses_it_for_a_new_scope() {
    let service = crate::service_test_support::CurrentService::new(None).await;
    let (_directory, app, node) = service.account().await;
    let count = publish(&app, &node).await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    let unlocked = app
        .unlock_local_device_password(
            &VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    let mut keys = Arc::new(RestoreCredentials {
        root,
        device: unlocked.duplicate_vault_session().unwrap(),
        nonce: [250; 32],
    });
    let stores = app
        .mailbox_catalog()
        .unwrap()
        .stores()
        .map(|source| source.pin().store_id())
        .collect::<Vec<_>>();
    let before = app
        .store()
        .mailbox()
        .recovery_download_progress(account)
        .unwrap();
    app.account_restore.backup_anchor.fail_next_raise();
    let result = gather(&app, &keys, node.endpoint(), &stores, None)
        .await
        .unwrap();
    assert!(result.issues.is_empty());
    assert_eq!(result.candidates.len(), 1);
    let journal = app.store().account_backup_adoptions();
    let identity = journal.restore_identity(account).unwrap();
    let floor = result.candidates[0].newest_backup().unwrap();
    assert_eq!(journal.restore_anchor(identity).unwrap(), Some(floor));
    app.account_restore
        .backup_anchor
        .ensure(app.store(), account)
        .unwrap();
    assert_eq!(journal.restore_anchor(identity).unwrap(), Some(floor));
    let original = result.candidates[0].job();
    assert_eq!(
        app.store()
            .mailbox()
            .record_progress(account, original)
            .unwrap()
            .unwrap()
            .row()
            .next_page,
        count
    );
    assert!(
        app.store()
            .mailbox()
            .recovery_download_progress(account)
            .unwrap()
            > before
    );
    let after = app
        .store()
        .mailbox()
        .recovery_download_progress(account)
        .unwrap();
    Arc::get_mut(&mut keys).unwrap().nonce = [251; 32];
    let again = gather(&app, &keys, node.endpoint(), &stores, None)
        .await
        .unwrap();
    assert_eq!(again.candidates[0].job(), original);
    assert_eq!(
        app.store()
            .mailbox()
            .recovery_download_progress(account)
            .unwrap(),
        after
    );
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    service.shutdown().await;
}
