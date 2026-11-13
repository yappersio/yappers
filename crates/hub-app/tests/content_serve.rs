use std::{path::Path, sync::Arc, time::Duration};

use hub_app::{
    ContentResourceCondition, ContentResourceSignals, ContentServePolicyRuntime, HubApp,
    LocalDiagnosticDirection, LocalDiagnosticOutcome, LocalDiagnosticProtocol,
    replace_content_resource_policy,
};
use hub_core::ids::{AccountId, ContentId};
use hub_net::{
    EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder, StoredCiphertextBlob,
};
use hub_store::{ContentPinOwnerId, ContentPinReason, ContentPinReference, ContentResourcePolicy};
use iroh::{Endpoint, EndpointAddr, SecretKey, Watcher};
use tokio::io::AsyncReadExt;

const TEST_TIMEOUT: Duration = Duration::from_secs(30);
const SIGNALS: ContentResourceSignals = ContentResourceSignals {
    network: ContentResourceCondition::Allowed,
    battery: ContentResourceCondition::Allowed,
};

#[derive(Clone, Copy)]
struct TestBlob {
    content_id: ContentId,
    stored: StoredCiphertextBlob,
}

#[tokio::test]
async fn blob_provider_enforces_reseed_policy_and_releases_serve_leases() {
    let root = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(&root.path().join("app"))).unwrap());
    let (account_id, provider_device) = initialize_serving_account(&app);
    let provider_store = FilesystemBlobStore::load(root.path().join("provider"))
        .await
        .unwrap();
    let reseed = import(
        &provider_store,
        root.path(),
        ContentId::from_bytes([0xc1; 32]),
        "reseed",
        b"opaque third-party ciphertext",
    )
    .await;
    let outgoing = import(
        &provider_store,
        root.path(),
        ContentId::from_bytes([0xc2; 32]),
        "outgoing",
        b"opaque sender ciphertext",
    )
    .await;
    let now_ms = system_now_ms();
    pin(&app, reseed, ContentPinReason::Reseed, [0xc3; 16], now_ms);
    pin(
        &app,
        outgoing,
        ContentPinReason::OutgoingTransfer,
        [0xc4; 16],
        now_ms,
    );
    // Manual fixture pins need the same verified backing as pins checked by the runtime.
    hub_app::reconcile_content_pins(&app, &provider_store, now_ms)
        .await
        .unwrap();
    for blob in [reseed, outgoing] {
        let record = app
            .store()
            .content_pins()
            .get(blob.content_id)
            .unwrap()
            .unwrap();
        assert!(
            app.store()
                .content_pins()
                .content_pin_verified(&record)
                .unwrap()
        );
    }

    // Test round 1, T38: resharing is on by default, so it starts off here.
    replace_content_resource_policy(
        &app,
        0,
        ContentResourcePolicy {
            enabled: false,
            ..ContentResourcePolicy::default()
        },
    )
    .unwrap();

    let (_signals_tx, signals_rx) = tokio::sync::watch::channel(SIGNALS);
    let runtime = ContentServePolicyRuntime::spawn(
        Arc::clone(&app),
        account_id,
        Arc::clone(&provider_device),
        hub_core::ids::IrohEndpointId::from_bytes(
            *SecretKey::from_bytes(&[0xc5; 32]).public().as_bytes(),
        ),
        provider_store.clone(),
        signals_rx,
    );
    let provider_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0xc5; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let router = HubRouterBuilder::new(provider_endpoint)
        .accept_blob_protocol(provider_store.protocol_with_managed_admission(runtime.events()))
        .unwrap()
        .spawn()
        .unwrap();
    let provider_addr = dialable_addr(router.endpoint()).await;
    let client_store = FilesystemBlobStore::load(root.path().join("client"))
        .await
        .unwrap();
    let client_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0xc6; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();

    let denied = tokio::time::timeout(
        TEST_TIMEOUT,
        client_store.download_ciphertext(
            &client_endpoint,
            provider_addr.clone(),
            reseed.content_id,
            reseed.stored.hash,
        ),
    )
    .await
    .expect("disabled reseed request timeout");
    assert!(denied.is_err());

    let direct = tokio::time::timeout(
        TEST_TIMEOUT,
        client_store.download_ciphertext(
            &client_endpoint,
            provider_addr.clone(),
            outgoing.content_id,
            outgoing.stored.hash,
        ),
    )
    .await
    .expect("outgoing request timeout")
    .unwrap();
    assert_eq!(direct, outgoing.stored);

    let policy = ContentResourcePolicy {
        enabled: true,
        ..ContentResourcePolicy::default()
    };
    replace_content_resource_policy(&app, 1, policy).unwrap();
    let downloaded = tokio::time::timeout(
        TEST_TIMEOUT,
        client_store.download_ciphertext(
            &client_endpoint,
            provider_addr,
            reseed.content_id,
            reseed.stored.hash,
        ),
    )
    .await
    .expect("enabled reseed request timeout")
    .unwrap();
    assert_eq!(downloaded, reseed.stored);
    let (_, mut reader) = client_store
        .open_verified_ciphertext(reseed.stored.hash)
        .await
        .unwrap();
    let mut ciphertext = Vec::new();
    reader.read_to_end(&mut ciphertext).await.unwrap();
    assert_eq!(ciphertext, b"opaque third-party ciphertext");

    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let reseed_leases = app
                .store()
                .content_pins()
                .list_active_leases(reseed.content_id)
                .unwrap();
            let outgoing_leases = app
                .store()
                .content_pins()
                .list_active_leases(outgoing.content_id)
                .unwrap();
            if reseed_leases.is_empty() && outgoing_leases.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("serve leases were not released");

    let diagnostics = app
        .activity()
        .recent_local_diagnostics(account_id, 3)
        .unwrap();
    assert_eq!(diagnostics.len(), 3);
    assert!(diagnostics.iter().all(|record| {
        record.observation.direction == LocalDiagnosticDirection::Outbound
            && record.observation.protocol == LocalDiagnosticProtocol::ContentProvider
            && record
                .observation
                .provider_detail
                .is_some_and(|detail| detail.endpoint_id_prefix.is_some())
    }));
    assert_eq!(
        diagnostics
            .iter()
            .filter(|record| record.observation.outcome == LocalDiagnosticOutcome::Accepted)
            .count(),
        2
    );
    assert_eq!(
        diagnostics
            .iter()
            .filter(|record| record.observation.outcome == LocalDiagnosticOutcome::Rejected)
            .count(),
        1
    );
    let reseed_content_prefix: [u8; 8] = reseed.content_id.as_bytes()[..8].try_into().unwrap();
    let reseed_hash_prefix: [u8; 8] = reseed.stored.hash.as_bytes()[..8].try_into().unwrap();
    assert!(diagnostics.iter().any(|record| {
        record.observation.byte_count == reseed.stored.ciphertext_size
            && record.observation.provider_detail.is_some_and(|detail| {
                detail.content_id_prefix == Some(reseed_content_prefix)
                    && detail.ciphertext_hash_prefix == reseed_hash_prefix
                    && detail.authorized_peer_account_id == Some(account_id)
            })
    }));

    client_store.shutdown().await.unwrap();
    client_endpoint.close().await;
    router.shutdown().await.unwrap();
    runtime.shutdown().await;
}

/// P6-S2: the provider serves single-blob GETs only. A push (which would
/// write to the store), a GetMany and an observe are refused on the wire with
/// a permission reset, and the pushed blob never reaches the provider's store.
#[tokio::test]
async fn blob_provider_refuses_push_get_many_and_observe_and_stores_nothing() {
    use iroh::endpoint::{ReadError, ReadToEndError};
    use iroh_blobs::protocol::{
        ChunkRangesSeq, ERR_PERMISSION, GetManyRequest, ObserveRequest, PushRequest, Request,
    };

    let root = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(&root.path().join("app"))).unwrap());
    let (account_id, provider_device) = initialize_serving_account(&app);
    let provider_store = FilesystemBlobStore::load(root.path().join("provider"))
        .await
        .unwrap();
    let (_signals_tx, signals_rx) = tokio::sync::watch::channel(SIGNALS);
    let runtime = ContentServePolicyRuntime::spawn(
        Arc::clone(&app),
        account_id,
        Arc::clone(&provider_device),
        hub_core::ids::IrohEndpointId::from_bytes(
            *SecretKey::from_bytes(&[0xc5; 32]).public().as_bytes(),
        ),
        provider_store.clone(),
        signals_rx,
    );
    let provider_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0xc5; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let router = HubRouterBuilder::new(provider_endpoint)
        .accept_blob_protocol(provider_store.protocol_with_managed_admission(runtime.events()))
        .unwrap()
        .spawn()
        .unwrap();
    let provider_addr = dialable_addr(router.endpoint()).await;
    let client_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0xc6; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let connection = client_endpoint
        .connect(provider_addr, iroh_blobs::ALPN)
        .await
        .unwrap();

    let pushed = b"bytes a peer tries to push into the provider's store";
    let pushed_hash = iroh_blobs::Hash::new(pushed);
    let refused = |result: Result<Vec<u8>, ReadToEndError>| {
        matches!(
            result,
            Err(ReadToEndError::Read(ReadError::Reset(code))) if code == ERR_PERMISSION
        )
    };

    // Push: the request type, the length-prefixed request, then data the
    // provider must never take.
    let request =
        postcard::to_stdvec(&PushRequest::new(pushed_hash, ChunkRangesSeq::root())).unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    send.write_all(&[8, u8::try_from(request.len()).unwrap()])
        .await
        .unwrap();
    send.write_all(&request).await.unwrap();
    let _ = send.write_all(&(pushed.len() as u64).to_le_bytes()).await;
    let _ = send.write_all(pushed).await;
    let _ = send.finish();
    let answer = tokio::time::timeout(TEST_TIMEOUT, recv.read_to_end(1024))
        .await
        .expect("the push is answered");
    assert!(refused(answer.clone()), "push answered {answer:?}");

    for request in [
        Request::GetMany(GetManyRequest::new(
            vec![pushed_hash],
            ChunkRangesSeq::root(),
        )),
        Request::Observe(ObserveRequest::new(pushed_hash)),
    ] {
        let (mut send, mut recv) = connection.open_bi().await.unwrap();
        send.write_all(&postcard::to_stdvec(&request).unwrap())
            .await
            .unwrap();
        send.finish().unwrap();
        let answer = tokio::time::timeout(TEST_TIMEOUT, recv.read_to_end(1024))
            .await
            .expect("the request is answered");
        assert!(refused(answer.clone()), "{request:?} answered {answer:?}");
    }

    assert_eq!(
        provider_store
            .ciphertext_status(hub_core::ids::CiphertextBlobHash::from_bytes(
                *pushed_hash.as_bytes()
            ))
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing,
        "a refused push wrote to the store"
    );

    connection.close(0u8.into(), b"done");
    client_endpoint.close().await;
    router.shutdown().await.unwrap();
    runtime.shutdown().await;
    provider_store.shutdown().await.unwrap();
}

async fn import(
    store: &FilesystemBlobStore,
    root: &Path,
    content_id: ContentId,
    name: &str,
    ciphertext: &[u8],
) -> TestBlob {
    let path = root.join(name);
    std::fs::write(&path, ciphertext).unwrap();
    let stored = store
        .import_pinned_ciphertext(path, content_id)
        .await
        .unwrap();
    TestBlob { content_id, stored }
}

fn pin(app: &HubApp, blob: TestBlob, reason: ContentPinReason, owner: [u8; 16], now_ms: u64) {
    app.store()
        .content_pins()
        .add_reference(
            blob.content_id,
            blob.stored.hash,
            blob.stored.ciphertext_size,
            ContentPinReference {
                owner_id: ContentPinOwnerId::from_bytes(owner),
                reason,
                created_at_ms: now_ms,
                expires_at_ms: None,
                retain_until_ms: now_ms,
            },
            now_ms,
        )
        .unwrap();
}

async fn dialable_addr(endpoint: &Endpoint) -> EndpointAddr {
    tokio::time::timeout(TEST_TIMEOUT, async {
        let mut watcher = endpoint.watch_addr();
        loop {
            let address = watcher.get();
            if !address.is_empty() {
                return address;
            }
            watcher.updated().await.unwrap();
        }
    })
    .await
    .expect("provider address did not become dialable")
}

fn system_now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// The existing rate/custody integration test now proves both transport endpoints belong to one real account.
/// Opaque blob/policy/timing/lease assertions remain unchanged; no additional endpoint or hosted traffic.
fn initialize_serving_account(app: &HubApp) -> (AccountId, Arc<hub_crypto::DeviceKeyBundle>) {
    use hub_core::{governance::GovernanceRefs, ids::IrohEndpointId};
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, OsEntropy, VaultPassword, VaultRecord,
    };
    let mnemonic=AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let mut entropy = OsEntropy;
    let provider = Arc::new(DeviceKeyBundle::generate(1, &mut entropy).unwrap());
    let requester = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
    let initial = root
        .authorize_device(
            &provider,
            IrohEndpointId::from_bytes(*SecretKey::from_bytes(&[0xc5; 32]).public().as_bytes()),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let password = VaultPassword::new("content-serve-own-device-fixture");
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let device_vault = VaultRecord::seal_device_password(
        root.account_id(),
        &provider,
        &IrohEndpointSecret::from_bytes([0xc5; 32]),
        &password,
        &mut entropy,
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &hub_store::InitialIdentity::new(root_vault, device_vault, initial.clone()).unwrap(),
        )
        .unwrap();
    let sibling = root
        .authorize_device(
            &requester,
            IrohEndpointId::from_bytes(*SecretKey::from_bytes(&[0xc6; 32]).public().as_bytes()),
            GovernanceRefs::new(vec![initial.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    app.store()
        .governance()
        .append(&sibling, &[initial.unsigned.governance_op_id])
        .unwrap();
    app.rebuild_current_account_authority(root.account_id())
        .unwrap();
    let authority = app.current_manifest_authority(root.account_id()).unwrap();
    let validated = authority
        .catalog()
        .validated_manifest(authority.manifest().manifest_id)
        .unwrap();
    app.store().manifests().put_trusted(&validated).unwrap();
    app.rebuild_account_view(root.account_id()).unwrap();
    (root.account_id(), provider)
}
