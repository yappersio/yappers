const TEST_PASSWORD: &str = "profile-photo-test";

use super::*;

#[test]
fn no_clobber_photo_publication_preserves_destination_and_failed_staging() {
    let directory = tempfile::tempdir().unwrap();
    let staging = directory.path().join("verified.staging");
    let destination = directory.path().join("published");
    let bytes = avatar();
    let mut staged = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)
        .unwrap();
    staged.write_all(bytes.as_slice()).unwrap();
    staged.sync_all().unwrap();
    custody::persist_staged_noclobber(&staging, &destination).unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), bytes.as_slice());
    std::fs::write(&staging, b"replacement must not overwrite").unwrap();
    let failure = custody::persist_staged_noclobber(&staging, &destination).unwrap_err();
    assert_eq!(failure.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&destination).unwrap(), bytes.as_slice());
    assert_eq!(
        std::fs::read(&staging).unwrap(),
        b"replacement must not overwrite"
    );
}

pub(super) fn avatar() -> ProfileSmallAvatar {
    let mut encoded = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], bytes: &[u8]| {
        encoded.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        encoded.extend_from_slice(kind);
        encoded.extend_from_slice(bytes);
        encoded.extend_from_slice(&[0; 4]);
    };
    let mut header = 1_u32.to_be_bytes().to_vec();
    header.extend_from_slice(&1_u32.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &[0x78; 8]);
    chunk(b"IEND", &[]);
    ProfileSmallAvatar::new(encoded).unwrap()
}

/// The same container with different image bytes, so a distinct revision.
pub(super) fn changed_avatar() -> ProfileSmallAvatar {
    let mut encoded = avatar().as_slice().to_vec();
    encoded[41] ^= 1;
    ProfileSmallAvatar::new(encoded).unwrap()
}

fn hash_verifications() -> u64 {
    PHOTO_VERIFICATIONS.with(std::cell::Cell::get)
}

fn has_staging_twin(app: &HubApp, account: AccountId, reference: &ProfileAvatarBlobRef) -> bool {
    let prefix = format!("{}.staging-", hex(reference.hash.as_bytes()));
    photo_path(app, account, reference)
        .parent()
        .unwrap()
        .read_dir()
        .unwrap()
        .any(|entry| {
            entry
                .map(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
                .unwrap_or(false)
        })
}

#[test]
fn verified_photo_survives_reopen_and_is_scoped_to_its_owner() {
    let directory = tempfile::tempdir().unwrap();
    let owner = AccountId::from_bytes([11; 32]);
    let other = AccountId::from_bytes([12; 32]);
    let photo = avatar();
    let reference;
    {
        let app = HubApp::open(Some(directory.path())).unwrap();
        reference = store_photo(&app, owner, &photo).unwrap();
        assert_eq!(store_photo(&app, owner, &photo).unwrap(), reference);
        assert!(read_photo(&app, other, &reference).unwrap().is_none());
    }
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        read_photo(&reopened, owner, &reference).unwrap(),
        Some(photo)
    );
}

#[test]
fn corrupt_hash_wrong_size_and_invalid_image_are_refused() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let owner = AccountId::from_bytes([13; 32]);
    let photo = avatar();
    let reference = store_photo(&app, owner, &photo).unwrap();
    let mut wrong_size = reference;
    wrong_size.bytes += 1;
    assert!(matches!(
        read_photo(&app, owner, &wrong_size),
        Err(ProfilePhotoError::Invalid)
    ));
    let mut corrupt = photo.as_slice().to_vec();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    std::fs::write(photo_path(&app, owner, &reference), &corrupt).unwrap();
    assert!(matches!(
        read_photo(&app, owner, &reference),
        Err(ProfilePhotoError::Invalid)
    ));
    let invalid = ProfileSmallAvatar::new(vec![1; 20]).unwrap();
    assert!(matches!(
        store_photo(&app, owner, &invalid),
        Err(ProfilePhotoError::Invalid)
    ));
}

#[test]
fn concurrent_same_hash_custody_never_exposes_partial_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let owner = AccountId::from_bytes([14; 32]);
    let photo = avatar();
    let reference = ProfileAvatarBlobRef::of(photo.as_slice()).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let app = Arc::clone(&app);
            let photo = photo.clone();
            scope.spawn(move || {
                assert_eq!(store_photo(&app, owner, &photo).unwrap(), reference);
                assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
            });
        }
    });
    assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
}

#[test]
fn custody_failure_does_not_publish_a_reference_or_modify_an_existing_photo() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let owner = AccountId::from_bytes([15; 32]);
    let other = AccountId::from_bytes([16; 32]);
    let photo = avatar();
    let reference = store_photo(&app, owner, &photo).unwrap();
    std::fs::write(custody::owner_directory(&app, other), b"blocked").unwrap();
    assert!(store_photo(&app, other, &photo).is_err());
    assert_eq!(read_photo(&app, owner, &reference).unwrap(), Some(photo));
}

#[test]
fn recovery_tick_rereads_nothing_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([21; 32]);
    let friend = AccountId::from_bytes([22; 32]);
    let reference = store_photo(&app, friend, &avatar()).unwrap();
    let mut state = PhotoRecoveryState::default();
    // A first-seen file is hashed exactly once.
    let before = hash_verifications();
    assert_eq!(
        retain_current_photo(&app, local, friend, &reference, &mut state),
        PhotoPresence::Present
    );
    assert_eq!(hash_verifications(), before + 1);
    // Nothing changed between ticks: metadata alone verifies the file.
    for _ in 0..3 {
        assert_eq!(
            retain_current_photo(&app, local, friend, &reference, &mut state),
            PhotoPresence::Present
        );
    }
    assert_eq!(hash_verifications(), before + 1);
    // A tick never deletes the file of the reference it just verified.
    assert!(photo_path(&app, friend, &reference).exists());
}

#[test]
fn superseded_friend_revision_is_evicted() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([23; 32]);
    let friend = AccountId::from_bytes([24; 32]);
    let first = store_photo(&app, friend, &avatar()).unwrap();
    let mut state = PhotoRecoveryState::default();
    assert_eq!(
        retain_current_photo(&app, local, friend, &first, &mut state),
        PhotoPresence::Present
    );
    assert!(photo_path(&app, friend, &first).exists());
    let changed = store_photo(&app, friend, &changed_avatar()).unwrap();
    // Adopting the newer revision deletes the superseded file, staging twin included.
    assert_eq!(
        retain_current_photo(&app, local, friend, &changed, &mut state),
        PhotoPresence::Present
    );
    assert!(!photo_path(&app, friend, &first).exists());
    assert!(!has_staging_twin(&app, friend, &first));
    assert!(photo_path(&app, friend, &changed).exists());
    // A reverted reference supersedes the newer file; the older one is fetched again.
    assert_eq!(
        retain_current_photo(&app, local, friend, &first, &mut state),
        PhotoPresence::Missing
    );
    assert!(!photo_path(&app, friend, &changed).exists());
}

#[test]
fn own_photos_are_never_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([25; 32]);
    let first = store_photo(&app, local, &avatar()).unwrap();
    let changed = store_photo(&app, local, &changed_avatar()).unwrap();
    let mut state = PhotoRecoveryState::default();
    assert_eq!(
        retain_current_photo(&app, local, local, &first, &mut state),
        PhotoPresence::Present
    );
    assert_eq!(
        retain_current_photo(&app, local, local, &changed, &mut state),
        PhotoPresence::Present
    );
    // Own-account photos are user content: every revision stays. No staging copy outlives its
    // publication (ADR 0067).
    assert!(photo_path(&app, local, &first).exists());
    assert!(!has_staging_twin(&app, local, &first));
    assert!(photo_path(&app, local, &changed).exists());
}

#[test]
fn a_stored_photo_is_sealed_and_a_left_staging_copy_is_settled_at_start() {
    let directory = tempfile::tempdir().unwrap();
    let local = AccountId::from_bytes([26; 32]);
    let photo = avatar();
    let (reference, path) = {
        let app = HubApp::open(Some(directory.path())).unwrap();
        let reference = store_photo(&app, local, &photo).unwrap();
        let path = photo_path(&app, local, &reference);
        let raw = std::fs::read(&path).unwrap();
        // Neither the image header nor its bytes are on disk, and the folder does not name
        // the account.
        assert!(
            !raw.windows(4)
                .any(|window| window == &photo.as_slice()[..4])
        );
        assert!(!path.to_string_lossy().contains(&hex(local.as_bytes())));
        assert_eq!(
            read_photo(&app, local, &reference)
                .unwrap()
                .unwrap()
                .as_slice(),
            photo.as_slice()
        );
        // A crash between the staging write and its publication leaves only the staging copy.
        let staging = path.with_file_name(format!(
            "{}.staging-{}",
            hex(reference.hash.as_bytes()),
            "0".repeat(64)
        ));
        std::fs::rename(&path, &staging).unwrap();
        (reference, path)
    };
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(path.exists());
    assert!(!has_staging_twin(&app, local, &reference));
    assert_eq!(
        read_photo(&app, local, &reference)
            .unwrap()
            .unwrap()
            .as_slice(),
        photo.as_slice()
    );
}

#[test]
fn damaged_friend_photo_is_discarded_and_can_be_refetched_without_rehashing_bad_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([26; 32]);
    let friend = AccountId::from_bytes([27; 32]);
    let photo = avatar();
    let reference = store_photo(&app, friend, &photo).unwrap();
    let mut corrupt = photo.as_slice().to_vec();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    let sealed = app
        .store()
        .data_key()
        .sealed_files(hub_crypto::DataPurpose::Avatars)
        .seal("profile-photo", &corrupt, &mut OsEntropy)
        .unwrap();
    std::fs::write(photo_path(&app, friend, &reference), &sealed).unwrap();
    let mut state = PhotoRecoveryState::default();
    let before = hash_verifications();
    assert_eq!(
        retain_current_photo(&app, local, friend, &reference, &mut state),
        PhotoPresence::Missing
    );
    assert_eq!(hash_verifications(), before + 1);
    // Unchanged damage keeps its per-tick verdict without another hash.
    assert_eq!(
        retain_current_photo(&app, local, friend, &reference, &mut state),
        PhotoPresence::Missing
    );
    assert_eq!(hash_verifications(), before + 1);
}

#[test]
fn current_account_endpoint_is_authorized_without_a_space_and_unknown_peers_are_denied() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = hub_crypto::VaultPassword::new("profile-photo-authorization");
    app.create_account(crate::InitialVaultProtector::Password(&password))
        .unwrap();
    let identity = app.store().local_identity().unwrap().unwrap();
    let owner = identity.account_id();
    let endpoint = identity.iroh_endpoint_id();
    assert!(authorize(&app, owner, endpoint, owner, endpoint).is_ok());
    assert!(matches!(
        authorize(
            &app,
            owner,
            endpoint,
            owner,
            IrohEndpointId::from_bytes([91; 32])
        ),
        Err(ProfilePhotoError::Unauthorized)
    ));
    assert!(matches!(
        authorize(
            &app,
            owner,
            endpoint,
            AccountId::from_bytes([92; 32]),
            endpoint
        ),
        Err(ProfilePhotoError::Unauthorized)
    ));
    assert!(matches!(
        authorize(
            &app,
            AccountId::from_bytes([93; 32]),
            endpoint,
            owner,
            endpoint
        ),
        Err(ProfilePhotoError::Unauthorized)
    ));
}

struct NetworkAccount {
    app: Arc<HubApp>,
    _directory: tempfile::TempDir,
}

impl NetworkAccount {
    fn new(initialized: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        if initialized {
            app.create_account(crate::InitialVaultProtector::Password(
                &hub_crypto::VaultPassword::new(TEST_PASSWORD),
            ))
            .unwrap();
            let identity = app.store().local_identity().unwrap().unwrap();
            let password = hub_crypto::VaultPassword::new(TEST_PASSWORD);
            let root = app
                .store()
                .vault()
                .unlock_root_password(
                    hub_store::VaultKey::new(
                        identity.account_id(),
                        hub_crypto::VaultRecordKind::Root,
                    ),
                    &password,
                    now_ms(),
                )
                .unwrap();
            let mnemonic = hub_crypto::AccountMnemonic::import(&root.backup_words()).unwrap();
            let device = app
                .unlock_local_device_password(&password, now_ms())
                .unwrap();
            let authority = app
                .current_manifest_authority(identity.account_id())
                .unwrap();
            crate::friend_test_support::install_local(
                &app,
                &mnemonic,
                device.signing_device(),
                authority.operations(),
            );
        }
        Self {
            app,
            _directory: directory,
        }
    }

    async fn siblings() -> (Self, Self) {
        use hub_crypto::{
            AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, VaultPassword, VaultRecord,
        };
        let apps = [Self::new(false), Self::new(false)];
        let mnemonic = AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let devices = [
            DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap(),
            DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap(),
        ];
        let secrets = [
            IrohEndpointSecret::generate(&mut OsEntropy).unwrap(),
            IrohEndpointSecret::generate(&mut OsEntropy).unwrap(),
        ];
        let operations: Vec<_> = (0..2)
            .map(|i| {
                root.authorize_device(
                    &devices[i],
                    IrohEndpointId::from_bytes(
                        *iroh::SecretKey::from_bytes(&secrets[i].to_bytes())
                            .public()
                            .as_bytes(),
                    ),
                    hub_core::governance::GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap()
            })
            .collect();
        let complete = hub_viewbase::validate_complete_governance(account, &operations).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        for i in 0..2 {
            let password = VaultPassword::new(TEST_PASSWORD);
            let root_vault =
                VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).unwrap();
            let device_vault = VaultRecord::seal_device_password(
                account,
                &devices[i],
                &secrets[i],
                &password,
                &mut OsEntropy,
            )
            .unwrap();
            apps[i]
                .app
                .store()
                .install_initial_identity(
                    &hub_store::InitialIdentity::new(
                        root_vault,
                        device_vault,
                        operations[i].clone(),
                    )
                    .unwrap(),
                )
                .unwrap();
            apps[i]
                .app
                .store()
                .governance()
                .merge_closure(&operations, &complete.reduction().governance_heads)
                .unwrap();
            // A real pairing activation persists both the governance closure and its validated
            // current manifest. The HubCard route guard intentionally requires that exact row.
            apps[i]
                .app
                .store()
                .manifests()
                .put_trusted(&catalog.validated_manifest(manifest.manifest_id).unwrap())
                .unwrap();
            let descriptor = crate::sync::AccountDocumentDescriptor::account_core(account).unwrap();
            apps[i]
                .app
                .rebuild_account(account, &[descriptor.body])
                .unwrap();
            apps[i].app.rebuild_account_view(account).unwrap();
        }
        let [owner, sibling] = apps;
        (owner, sibling)
    }
}

struct PhotoServer {
    node: crate::LocalDeviceNode,
    router: hub_net::HubRouter,
}
impl PhotoServer {
    async fn start(app: Arc<HubApp>, mode: hub_net::EndpointMode) -> Result<Self, String> {
        let node = app
            .unlock_local_device_password(&hub_crypto::VaultPassword::new(TEST_PASSWORD), now_ms())
            .map_err(|error| error.to_string())?
            .bind(mode)
            .await
            .map_err(|error| error.to_string())?;
        node.prepare_local_hub_card(&app, now_ms())
            .map_err(|error| format!("prepare local card: {error}"))?;
        let identity = node.identity();
        let device = node.shared_signing_device();
        let authority = app
            .current_manifest_authority(identity.account_id())
            .map_err(|error| error.to_string())?;
        let catalog = crate::DeviceCatalogIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.manifest().clone(),
        )
        .map_err(|error| error.to_string())?;
        let governance = crate::PeerGovernanceIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.manifest().clone(),
        )
        .map_err(|error| error.to_string())?;
        let request = crate::FriendRequestIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority.clone(),
        )
        .map_err(|error| error.to_string())?;
        let packet = crate::FriendPacketIngress::new_with_authority(
            Arc::clone(&app),
            Arc::clone(&device),
            authority,
        )
        .map_err(|error| error.to_string())?;
        let router = hub_net::HubRouterBuilder::new(node.endpoint().clone())
            .accept_handler(
                hub_net::HubProtocol::ProfilePhoto,
                ProfilePhotoHandler::new(
                    Arc::clone(&app),
                    identity.account_id(),
                    identity.iroh_endpoint_id(),
                ),
            )
            .map_err(|error| error.to_string())?
            .accept_handler(
                hub_net::HubProtocol::FriendRequest,
                hub_net::FriendRequestHandler::new(request),
            )
            .map_err(|error| error.to_string())?
            .accept_handler(
                hub_net::HubProtocol::FriendPacket,
                hub_net::FriendPacketHandler::new(packet),
            )
            .map_err(|error| error.to_string())?
            .accept_handler(
                hub_net::HubProtocol::DeviceSync,
                crate::sync::DeviceSyncHandler::new(
                    app,
                    Arc::clone(&device),
                    crate::sync::DeviceSyncRuntimeConfig::production(),
                ),
            )
            .map_err(|error| error.to_string())?
            .accept_handler(
                hub_net::HubProtocol::DeviceCatalog,
                hub_net::DeviceCatalogHandler::new(catalog),
            )
            .map_err(|error| error.to_string())?
            .accept_handler(
                hub_net::HubProtocol::PeerGovernance,
                hub_net::PeerGovernanceHandler::new(governance),
            )
            .map_err(|error| error.to_string())?
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(Self { node, router })
    }
    fn identity(&self) -> hub_store::LocalIdentity {
        self.node.identity()
    }
    fn endpoint(&self) -> &IrohEndpoint {
        self.node.endpoint()
    }
    fn endpoint_addr(&self) -> hub_net::IrohEndpointAddr {
        self.node.endpoint().addr()
    }
    fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        self.node.shared_signing_device()
    }
    async fn shutdown(self) -> Result<(), ()> {
        self.router.shutdown().await.map_err(|_| ())?;
        self.node.shutdown().await;
        Ok(())
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}

async fn bounded<F: std::future::Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .expect("photo fixture deadline")
}

async fn mailbox(marker: u8) -> IrohEndpoint {
    hub_net::EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[marker; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap()
}

async fn request_framed(
    endpoint: &IrohEndpoint,
    provider: &PhotoServer,
    requester: AccountId,
    reference: &ProfileAvatarBlobRef,
) -> Result<Option<ProfileSmallAvatar>, ProfilePhotoError> {
    let connection = hub_net::HubDialer::new(hub_net::HubProtocol::ProfilePhoto)
        .connect(endpoint, provider.endpoint_addr())
        .await?;
    let mut stream = connection.open_bi().await?;
    let request = hub_core::profile_photo::ProfilePhotoRequest {
        version: hub_core::wire::WireVersion::new(),
        owner_account: provider.identity().account_id(),
        requester_account: requester,
        photo: *reference,
        ext: Default::default(),
    };
    hub_net::write_wire_body(stream.send_mut(), &request, PROVIDER_TIMEOUT).await?;
    stream.finish_request()?;
    let response: hub_core::profile_photo::ProfilePhotoResponse =
        hub_net::read_wire_body(stream.recv_mut(), PROVIDER_TIMEOUT).await?;
    stream.require_response_end(PROVIDER_TIMEOUT).await?;
    if let Some(photo) = &response.photo {
        verify(reference, photo.as_slice())?;
    }
    Ok(response.photo)
}

fn revoke_sibling(app: &HubApp, device: hub_core::ids::DeviceId, generation: u32) {
    let owner = app.store().local_identity().unwrap().unwrap().account_id();
    let proof = app.current_manifest_proof(owner).unwrap();
    let proof: hub_core::manifest::ManifestGovernanceProof =
        hub_core::codec::decode_canonical_body(proof.as_slice()).unwrap();
    let height = proof
        .governance_operations
        .as_slice()
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(owner, hub_crypto::VaultRecordKind::Root),
            &hub_crypto::VaultPassword::new(TEST_PASSWORD),
            0,
        )
        .unwrap();
    let operation = root
        .root()
        .revoke_device(
            device,
            generation,
            0,
            None,
            proof
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            height,
        )
        .unwrap();
    let mut operations = proof.governance_operations.as_slice().to_vec();
    operations.push(operation.clone());
    let advanced = hub_viewbase::validate_complete_governance(owner, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog.validate_and_insert(&advanced, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &operation,
            proof
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .as_slice(),
            &catalog.validated_manifest(advanced.manifest_id).unwrap(),
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sibling_without_a_space_fetches_after_sync_and_revocation_before_send_denies_it() {
    let (owner, sibling) = NetworkAccount::siblings().await;
    let mailbox_endpoint = mailbox(0x9a).await;
    let server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let node = bounded(
        sibling
            .app
            .unlock_local_device_password(&hub_crypto::VaultPassword::new(TEST_PASSWORD), now_ms())
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly),
    )
    .await
    .unwrap();
    let photo = avatar();
    let reference = store_photo(&owner.app, server.identity().account_id(), &photo).unwrap();
    assert_eq!(
        bounded(request_framed(
            node.endpoint(),
            &server,
            node.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo.clone())
    );
    assert_eq!(
        bounded(fetch_profile_photo(
            &sibling.app,
            node.endpoint(),
            node.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo.clone())
    );

    let mut changed = photo.as_slice().to_vec();
    changed[41] ^= 1;
    let changed = ProfileSmallAvatar::new(changed).unwrap();
    owner
        .app
        .profile_authoring()
        .set(
            &server.signing_device(),
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Photo owner".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Set(changed.clone()),
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            now_ms(),
        )
        .unwrap();
    let reference = owner
        .app
        .profile_avatar_reference(server.identity().account_id())
        .unwrap()
        .unwrap();
    assert!(
        read_photo(&sibling.app, node.identity().account_id(), &reference)
            .unwrap()
            .is_none()
    );
    let worker = ProfilePhotoRuntime::spawn(
        Arc::clone(&sibling.app),
        node.endpoint().clone(),
        node.identity().account_id(),
        node.shared_signing_device(),
        None,
    );
    bounded(sibling.app.account_sync().sync_peer(
        &node,
        server.endpoint_addr(),
        server.identity().device_id(),
        server.identity().device_generation(),
        &mut OsEntropy,
    ))
    .await
    .unwrap();
    bounded(async {
        loop {
            if sibling
                .app
                .profile_avatar(node.identity().account_id())
                .ok()
                .flatten()
                == Some(changed.clone())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    bounded(worker.shutdown()).await.unwrap();
    let app = Arc::clone(&owner.app);
    let identity = node.identity();
    before_send_hooks().lock().unwrap().insert(
        Arc::as_ptr(&owner.app) as usize,
        Box::new(move || {
            revoke_sibling(&app, identity.device_id(), identity.device_generation());
        }),
    );
    assert!(
        bounded(request_framed(
            node.endpoint(),
            &server,
            node.identity().account_id(),
            &reference
        ))
        .await
        .is_err()
    );
    assert!(
        bounded(request_framed(
            node.endpoint(),
            &server,
            node.identity().account_id(),
            &reference
        ))
        .await
        .is_err()
    );
    bounded(node.shutdown()).await;
    bounded(server.shutdown()).await.unwrap();
    bounded(mailbox_endpoint.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unresolved_own_reference_recovers_on_the_same_selected_operation_without_a_new_profile_edit()
 {
    let (owner, sibling) = NetworkAccount::siblings().await;
    let mailbox_endpoint = mailbox(0x9e).await;
    let server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let node = bounded(
        sibling
            .app
            .unlock_local_device_password(&hub_crypto::VaultPassword::new(TEST_PASSWORD), now_ms())
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly),
    )
    .await
    .unwrap();
    let photo = avatar();
    let written = owner
        .app
        .profile_authoring()
        .set(
            &server.signing_device(),
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Pending photo".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Set(photo.clone()),
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            now_ms(),
        )
        .unwrap();
    bounded(sibling.app.account_sync().sync_peer(
        &node,
        server.endpoint_addr(),
        server.identity().device_id(),
        server.identity().device_generation(),
        &mut OsEntropy,
    ))
    .await
    .unwrap();
    let account = node.identity().account_id();
    assert_eq!(
        sibling
            .app
            .current_checkpoint(account)
            .unwrap()
            .snapshot
            .id_body
            .profile
            .unwrap()
            .operation_id,
        written.operation_id
    );
    let reference = owner
        .app
        .profile_avatar_reference(account)
        .unwrap()
        .unwrap();
    assert!(
        read_photo(&sibling.app, account, &reference)
            .unwrap()
            .is_none()
    );
    let mut state = PhotoRecoveryState::default();
    fail_next_reference_lookup(&sibling.app, account);
    let first_due = bounded(recover_photos(
        &sibling.app,
        node.endpoint(),
        account,
        &node.shared_signing_device(),
        None,
        &mut state,
    ))
    .await;
    assert!(first_due.is_some());
    assert!(matches!(
        sibling.app.profile_avatar(account),
        Err(crate::ProfileAvatarError::PhotoPending)
    ));
    bounded(recover_photos(
        &sibling.app,
        node.endpoint(),
        account,
        &node.shared_signing_device(),
        None,
        &mut state,
    ))
    .await;
    assert_eq!(sibling.app.profile_avatar(account).unwrap(), Some(photo));
    assert_eq!(
        sibling
            .app
            .current_checkpoint(account)
            .unwrap()
            .snapshot
            .id_body
            .profile
            .unwrap()
            .operation_id,
        written.operation_id
    );
    // App-content #5: every photo is present; the one thing left due is the own-photo custody
    // retry that the first pass's unresolved reference backed off. The runtime sleeps until
    // that deadline or the next change, never on a fixed tick.
    let idle_due = bounded(recover_photos(
        &sibling.app,
        node.endpoint(),
        account,
        &node.shared_signing_device(),
        None,
        &mut state,
    ))
    .await;
    assert_eq!(idle_due, state.own_custody_due());
    bounded(node.shutdown()).await;
    bounded(server.shutdown()).await.unwrap();
    mailbox_endpoint.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn friends_fetch_without_a_space_but_unaccepted_and_blocked_peers_are_denied() {
    let owner = NetworkAccount::new(true);
    let friend = NetworkAccount::new(true);
    let mailbox_endpoint = mailbox(0x9b).await;
    let owner_server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let friend_server = bounded(PhotoServer::start(
        Arc::clone(&friend.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let photo = avatar();
    let reference = store_photo(&owner.app, owner_server.identity().account_id(), &photo).unwrap();
    assert!(
        bounded(request_framed(
            friend_server.endpoint(),
            &owner_server,
            friend_server.identity().account_id(),
            &reference
        ))
        .await
        .is_err()
    );
    befriend(&owner.app, &owner_server, &friend.app, &friend_server).await;
    assert_eq!(
        bounded(request_framed(
            friend_server.endpoint(),
            &owner_server,
            friend_server.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo.clone())
    );
    assert_eq!(
        bounded(fetch_profile_photo(
            &friend.app,
            friend_server.endpoint(),
            owner_server.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo)
    );
    let app = Arc::clone(&owner.app);
    let device = owner_server.signing_device();
    let peer = friend_server.identity().account_id();
    before_send_hooks().lock().unwrap().insert(
        Arc::as_ptr(&owner.app) as usize,
        Box::new(move || {
            app.friend_private_decisions()
                .block(&device, peer, now_ms())
                .unwrap();
        }),
    );
    assert!(
        bounded(request_framed(
            friend_server.endpoint(),
            &owner_server,
            peer,
            &reference
        ))
        .await
        .is_err()
    );
    assert!(
        bounded(request_framed(
            friend_server.endpoint(),
            &owner_server,
            peer,
            &reference
        ))
        .await
        .is_err()
    );
    bounded(friend_server.shutdown()).await.unwrap();
    bounded(owner_server.shutdown()).await.unwrap();
    bounded(mailbox_endpoint.close()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stranger_cannot_reserve_all_photo_connections_with_one_endpoint() {
    let owner = NetworkAccount::new(true);
    let mailbox_endpoint = mailbox(0x9c).await;
    let server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let secret = iroh::SecretKey::from_bytes(&[0xca; 32]);
    let a = hub_net::EndpointConfig::new(secret.clone(), hub_net::EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let b = hub_net::EndpointConfig::new(secret, hub_net::EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let first = bounded(a.connect(server.endpoint_addr(), PROFILE_PHOTO_ALPN))
        .await
        .unwrap();
    let (mut held, _read) = bounded(first.open_bi()).await.unwrap();
    held.write_all(&[0]).await.unwrap();
    // A second physical connection from the same authenticated endpoint is refused;
    // it cannot acquire the other seven protocol permits while the first header stalls.
    let second = bounded(b.connect(server.endpoint_addr(), PROFILE_PHOTO_ALPN))
        .await
        .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), second.closed()).await;
    assert!(
        closed.is_ok(),
        "one stranger endpoint acquired a second photo connection"
    );
    let (_, sibling) = NetworkAccount::siblings().await;
    // Unknown requesters are refused promptly rather than consuming a photo-read window.
    let node = sibling
        .app
        .unlock_local_device_password(&hub_crypto::VaultPassword::new(TEST_PASSWORD), now_ms())
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let reference = store_photo(&owner.app, server.identity().account_id(), &avatar()).unwrap();
    assert!(
        bounded(request_framed(
            node.endpoint(),
            &server,
            node.identity().account_id(),
            &reference
        ))
        .await
        .is_err()
    );
    held.reset(1_u8.into()).unwrap();
    bounded(node.shutdown()).await;
    bounded(server.shutdown()).await.unwrap();
    a.close().await;
    b.close().await;
    mailbox_endpoint.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_friend_cache_is_refetched_through_the_authenticated_framed_protocol() {
    let owner = NetworkAccount::new(true);
    let friend = NetworkAccount::new(true);
    let mailbox_endpoint = mailbox(0x9d).await;
    let server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let receiver = bounded(PhotoServer::start(
        Arc::clone(&friend.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let photo = avatar();
    owner
        .app
        .profile_authoring()
        .set(
            &server.signing_device(),
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Photo owner".to_owned())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Set(photo.clone()),
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            now_ms(),
        )
        .unwrap();
    befriend(&owner.app, &server, &friend.app, &receiver).await;
    // Cache the real signed current card just as FriendPacketIngress does after delivery.
    let profile = owner
        .app
        .profile_search()
        .author_local_profile_card(&server.signing_device(), now_ms())
        .unwrap();
    friend
        .app
        .profile_search()
        .cache_peer_profile_card(receiver.identity().account_id(), &profile.card, now_ms())
        .unwrap();
    let reference = owner
        .app
        .profile_avatar_reference(server.identity().account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        bounded(fetch_profile_photo(
            &friend.app,
            receiver.endpoint(),
            server.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo.clone())
    );
    let mut bad = photo.as_slice().to_vec();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    std::fs::write(
        photo_path(&friend.app, server.identity().account_id(), &reference),
        &bad,
    )
    .unwrap();
    assert_eq!(
        bounded(fetch_profile_photo(
            &friend.app,
            receiver.endpoint(),
            server.identity().account_id(),
            &reference
        ))
        .await
        .unwrap(),
        Some(photo.clone())
    );
    assert_eq!(
        read_photo(&friend.app, server.identity().account_id(), &reference).unwrap(),
        Some(photo)
    );
    bounded(receiver.shutdown()).await.unwrap();
    bounded(server.shutdown()).await.unwrap();
    mailbox_endpoint.close().await;
}

/// LOW-5 (TH-32): a photo request's standing is judged within the protocol's work permits.
/// While other answers hold them all, a request is read and then waits; once one is free it is
/// judged, and an unknown requester is refused as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_photo_request_waits_for_the_owners_work_permits() {
    let owner = NetworkAccount::new(true);
    let mailbox_endpoint = mailbox(0x9d).await;
    let server = bounded(PhotoServer::start(
        Arc::clone(&owner.app),
        hub_net::EndpointMode::LocalOnly,
    ))
    .await
    .unwrap();
    let (_, unknown) = NetworkAccount::siblings().await;
    let node = unknown
        .app
        .unlock_local_device_password(&hub_crypto::VaultPassword::new(TEST_PASSWORD), now_ms())
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    let reference = store_photo(&owner.app, server.identity().account_id(), &avatar()).unwrap();
    let held = owner
        .app
        .responder_work
        .hold_all_for_test(crate::responder_work::ResponderProtocol::ProfilePhoto);
    {
        let request = request_framed(
            node.endpoint(),
            &server,
            node.identity().account_id(),
            &reference,
        );
        tokio::pin!(request);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut request)
                .await
                .is_err(),
            "the request waits for a work permit"
        );
        drop(held);
        assert!(
            bounded(request).await.is_err(),
            "the unknown requester is refused"
        );
    }
    bounded(node.shutdown()).await;
    bounded(server.shutdown()).await.unwrap();
    mailbox_endpoint.close().await;
}

async fn befriend(owner: &HubApp, source: &PhotoServer, friend: &HubApp, target: &PhotoServer) {
    crate::friend_test_support::know_peer(owner, friend);
    crate::friend_test_support::know_peer(friend, owner);
    let now = now_ms();
    let account = source.identity().account_id();
    let peer = target.identity().account_id();
    let request = owner
        .friend_authoring()
        .request(
            source.signing_device(),
            owner.current_manifest_authority(account).unwrap(),
            owner.prepared_local_hub_card(now).unwrap().unwrap().card(),
            friend.prepared_local_hub_card(now).unwrap().unwrap().card(),
            hub_core::friend::FriendDisplayName::new("Photo owner".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    bounded(hub_net::FriendRequestClient::new().send_request(
        source.endpoint(),
        target.endpoint().addr(),
        &request.request,
    ))
    .await
    .unwrap();
    crate::friend_test_support::admit_request(
        friend,
        target.signing_device().as_ref(),
        &request.request,
        owner
            .current_manifest_authority(account)
            .unwrap()
            .operations(),
        now,
    )
    .unwrap();
    let accepted = friend
        .friend_authoring()
        .accept(
            target.signing_device(),
            friend.current_manifest_authority(peer).unwrap(),
            friend.prepared_local_hub_card(now).unwrap().unwrap().card(),
            account,
            request.request_id,
            now + 1,
            &mut OsEntropy,
        )
        .unwrap();
    let receipt = bounded(hub_net::FriendRequestClient::new().send(
        target.endpoint(),
        source.endpoint().addr(),
        &hub_net::FriendControlBody::decision(accepted.decision),
        &accepted.authority_plan,
    ))
    .await
    .unwrap();
    friend
        .deliveries()
        .apply_receipt_exchange(&receipt, now + 1)
        .unwrap();
}
