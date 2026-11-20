use std::sync::Arc;

use hub_core::{
    bounded::BoundedString,
    codec::decode_canonical_body,
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{ManifestGovernanceProof, RelayUrls},
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingQrPayload, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    },
    wire::{PairingMode, PairingNonce, WireVersion},
};
#[cfg(windows)]
use hub_core::{
    codec::encode_canonical_body,
    domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{
        DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned, derive_operation_id,
    },
    wire::{AccountOperationKind, DeviceOperationKind},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, IrohEndpointSecret};
#[cfg(windows)]
use hub_net::PeerGovernanceHandler;
use hub_net::{
    DeviceCatalogHandler, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    ManifestRefreshHandler, PairingClient, PairingHandler,
};
#[cfg(windows)]
use hub_store::SourceSelector;
use hub_store::{LocalIdentityKind, PairingBootstrapStage, VaultKey};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
#[cfg(windows)]
use hub_viewbase::{SourceRejectionReason, reduce_source_generation};
use iroh::SecretKey;

use super::*;
use crate::{
    DeviceCatalogIngress, ManifestRefreshIngress, ManifestRefreshRoute, PairingConfirmationService,
    PairingNow,
    pairing_service::tests::pairing_manifest_authority,
    sync::{AccountDocumentDescriptor, DeviceSyncHandler, DeviceSyncRuntimeConfig},
};
#[cfg(windows)]
use crate::{
    PeerGovernanceIngress,
    sync::{
        DeviceSyncClient, DeviceSyncNetworkError, DeviceSyncTarget, DocumentActor, DocumentLimits,
    },
};

mod pairing;
#[cfg(windows)]
mod revoke;

#[cfg(windows)]
use pairing::sync_joiner_account;
use pairing::{blind_pair_and_catch_up, refresh_joiner_manifest};
#[cfg(windows)]
use revoke::{
    assert_revoked_sync_fails, assert_unseen_is_frozen, author_unseen_operation,
    revoke_empty_source,
};

struct Joiner {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    transport: SecretKey,
    transcript: PairingPreAuthorizationTranscript,
    session_secret: [u8; 32],
}

impl Joiner {
    fn new(
        approver_app: &HubApp,
        fixture: &Fixture,
        device_seed: u8,
        transport_seed: u8,
        session_seed: u8,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let device =
            Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(device_seed)).unwrap());
        let transport = SecretKey::from_bytes(&[transport_seed; 32]);
        let proof_bytes = manifest_proof(approver_app, fixture.root.account_id());
        let proof =
            decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice()).unwrap();
        let manifest = proof.manifest.decode().unwrap();
        let approver = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == fixture.approver.device_id())
            .unwrap();
        let session_id = PairingSessionId::from_bytes([session_seed; 16]);
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: endpoint_id(&transport),
            initiator_device_id: device.device_id(),
            proposed_device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".to_owned())
                    .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([session_seed.wrapping_add(1); 32]),
        };
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: fixture.root.account_id(),
            approver_endpoint_id: endpoint_id(&fixture.approver_transport),
            approver_device_id: fixture.approver.device_id(),
            approver_device_generation: fixture.approver.generation(),
            approver_manifest_id: proof.manifest.decode().unwrap().manifest_id,
            approver_encryption_public_key: approver.encryption_public_key,
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([session_seed.wrapping_add(2); 32]),
            manifest_authority: pairing_manifest_authority(&proof, &fixture.approver, session_id),

            ext: Default::default(),
        };
        Self {
            _directory: directory,
            app,
            device,
            transport,
            transcript: PairingPreAuthorizationTranscript {
                version: WireVersion::new(),
                offer,
                challenge,
            },
            session_secret: [session_seed.wrapping_add(3); 32],
        }
    }

    fn qr_payload(&self) -> PairingQrPayload {
        PairingQrPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            offer: self.transcript.offer.clone(),
            session_secret: self.secret(),
        }
    }

    fn secret(&self) -> PairingSessionSecret {
        PairingSessionSecret::from_bytes(self.session_secret)
    }
}

#[cfg(windows)]
#[tokio::test]
async fn three_blind_paired_devices_sync_and_a_revoked_one_is_frozen_out() {
    let fixture = Fixture::new();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
    install_initial_governance(&approver_app, &fixture);

    let device_b = Joiner::new(&approver_app, &fixture, 10, 41, 50);
    let descriptor = blind_pair_and_catch_up(
        &approver_app,
        &fixture,
        &device_b,
        None,
        PatternEntropy(100),
    )
    .await;

    let device_c = Joiner::new(&approver_app, &fixture, 30, 43, 60);
    blind_pair_and_catch_up(
        &approver_app,
        &fixture,
        &device_c,
        Some(&descriptor),
        PatternEntropy(110),
    )
    .await;

    let pre_revoke_manifest = current_manifest(&approver_app, fixture.root.account_id());
    assert_active_devices(
        &pre_revoke_manifest,
        &[&fixture.approver, &device_b.device, &device_c.device],
    );
    publish_approver_route(&approver_app, &fixture);
    refresh_joiner_manifest(&approver_app, &fixture, &device_b, 1, 70).await;

    let unseen = author_unseen_operation(&device_c, &descriptor, pre_revoke_manifest.manifest_id);
    let post_revoke_manifest = revoke_empty_source(&approver_app, &fixture, &device_c, &descriptor);
    assert!(!manifest_has_device(
        &post_revoke_manifest,
        device_c.device.device_id()
    ));
    let sync_report = sync_joiner_account(&approver_app, &fixture, &device_b, 2, 71).await;
    assert!(sync_report.manifest_refreshed);
    assert_eq!(sync_report.manifest_id, post_revoke_manifest.manifest_id);

    assert_revoked_sync_fails(&approver_app, &fixture, &device_c, &descriptor).await;
    assert_unseen_is_frozen(
        &approver_app,
        &device_c,
        &unseen,
        &pre_revoke_manifest,
        &post_revoke_manifest,
    );

    let view_a = approver_app
        .rebuild_account(
            fixture.root.account_id(),
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    let view_b = device_b
        .app
        .rebuild_account(
            fixture.root.account_id(),
            std::slice::from_ref(&descriptor.body),
        )
        .unwrap();
    assert_eq!(view_b.account.snapshot(), view_a.account.snapshot());
    assert_eq!(
        view_a.account.snapshot().id_body.manifest,
        post_revoke_manifest
    );

    let Joiner {
        _directory,
        app,
        device: _,
        transport: _,
        transcript: _,
        session_secret: _,
    } = device_b;
    let persisted_directory = _directory.keep();
    drop(app);
    let reopened = HubApp::open(Some(&persisted_directory)).unwrap();
    let identity = reopened.store().local_identity().unwrap().unwrap();
    assert_eq!(identity.kind(), LocalIdentityKind::Paired);
    assert_eq!(identity.account_id(), fixture.root.account_id());
    drop(reopened);
    std::fs::remove_dir_all(persisted_directory).unwrap();
}

/// SW-27: a paired sibling that accepts another device's activation, as pairing recovery does
/// while the approver is offline, must advance its own ready writer authority in the same
/// commit. Otherwise the startup audit rejects its store and its writer stays unauthorized.
#[tokio::test]
async fn paired_sibling_accepting_activation_reopens_with_current_ready_writer() {
    let fixture = Fixture::new();
    let account_id = fixture.root.account_id();
    let approver_directory = tempfile::tempdir().unwrap();
    let approver_app = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
    install_initial_governance(&approver_app, &fixture);
    let device_b = Joiner::new(&approver_app, &fixture, 10, 41, 50);
    blind_pair_and_catch_up(
        &approver_app,
        &fixture,
        &device_b,
        None,
        PatternEntropy(100),
    )
    .await;

    // The approver authorizes a third device, and the paired sibling learns it.
    let device_c = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
    let operations = governance_operations(&approver_app, account_id);
    let complete = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let height = complete
        .reduction()
        .accepted
        .iter()
        .map(|node| node.logical_height)
        .max()
        .unwrap()
        + 1;
    let authorization = fixture
        .root
        .authorize_pending_device(
            &device_c,
            IrohEndpointId::from_bytes([44; 32]),
            GovernanceRefs::new(manifest.id_body.governance_heads.clone().into_inner()).unwrap(),
            height,
        )
        .unwrap();
    let mut candidate = operations;
    candidate.push(authorization.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let pending_manifest = validate_complete_governance(account_id, &candidate)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(&pending_manifest, &candidate)
        .unwrap();
    approver_app
        .store()
        .append_governance_with_manifest(
            &authorization,
            manifest.id_body.governance_heads.as_slice(),
            &catalog
                .validated_manifest(pending_manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();
    approver_app
        .rebuild_current_account_authority(account_id)
        .unwrap();
    publish_approver_route(&approver_app, &fixture);
    refresh_joiner_manifest(&approver_app, &fixture, &device_b, 1, 70).await;
    assert_eq!(
        current_manifest(&device_b.app, account_id).manifest_id,
        pending_manifest.manifest_id
    );

    // The approver is offline: the sibling accepts the new device's signed activation.
    let activation = device_c
        .signing_key()
        .activate_device(
            hub_core::governance::DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id,
                device_id: device_c.device_id(),
                device_generation: device_c.generation(),
                authorization_op_id: authorization.unsigned.governance_op_id,
                bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                    [85; 32],
                ),
            },
            GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
            height + 1,
        )
        .unwrap();
    let authority =
        crate::pairing_activation::accept_pairing_activation(device_b.app.store(), &activation)
            .unwrap();
    device_b.app.install_current_authority(&authority).unwrap();
    let active_manifest_id = authority.manifest().manifest_id;
    assert_ne!(active_manifest_id, pending_manifest.manifest_id);

    let Joiner {
        _directory: directory,
        app,
        ..
    } = device_b;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap_or_else(|error| {
        panic!("a paired sibling must reopen after accepting an activation: {error}")
    });
    assert_eq!(
        reopened
            .rebuild_current_account_authority(account_id)
            .unwrap()
            .manifest_id,
        active_manifest_id
    );
    let ready = reopened
        .store()
        .pairing_bootstraps()
        .get(account_id)
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        hub_store::PairingWriterAuthority::Enabled(active_manifest_id)
    );
}

fn current_manifest(app: &HubApp, account_id: AccountId) -> hub_core::manifest::DeviceManifest {
    validate_complete_governance(account_id, &governance_operations(app, account_id))
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone()
}

/// Admits the approver's own signed route, as its running device publishes one. A same-account
/// manifest refresh responder must advertise its current route, which it selects at the wall
/// clock and the refreshing device admits at the wall clock, so the route is issued now.
fn publish_approver_route(app: &HubApp, fixture: &Fixture) {
    let account_id = fixture.root.account_id();
    let operations = governance_operations(app, account_id);
    let authority = validate_complete_governance(account_id, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap();
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let route = fixture
        .approver
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            device_id: fixture.approver.device_id(),
            device_generation: fixture.approver.generation(),
            route_generation: 1,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + 600_000,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    app.store()
        .device_routes()
        .admit(&authority, &route, now_ms)
        .unwrap();
}

fn endpoint_id(secret: &SecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

#[cfg(windows)]
fn manifest_has_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device_id: hub_core::ids::DeviceId,
) -> bool {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| entry.device_id == device_id)
}

#[cfg(windows)]
fn assert_active_devices(
    manifest: &hub_core::manifest::DeviceManifest,
    devices: &[&Arc<DeviceKeyBundle>],
) {
    for device in devices {
        assert!(manifest_has_device(manifest, device.device_id()));
    }
}
