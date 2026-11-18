#![cfg(windows)]

use hub_app::{HubApp, SyncAuthorityStateError, sync::AuthorizedPeerError};
use hub_core::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceEnvelope, GovernanceRefs, OperationIdBody, ScopeIdBody,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, ManifestId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, RelayUrls},
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshClosureIdBody,
        ManifestRefreshEvidenceEntry, ManifestRefreshEvidenceSetHashBody, ManifestRefreshRequest,
        ManifestRefreshRequestUnsigned, derive_manifest_refresh_envelope_digest,
        derive_manifest_refresh_evidence_set_hash, derive_manifest_refresh_route_hash,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingDirectAddresses,
        PairingPreAuthorizationTranscript, PairingRelayUrls, PairingSessionOffer,
        PairingSessionSecret,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{
        CatalogRequestNonce, DeviceOperationKind, DocumentKind, PairingMode, PairingNonce,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PairingExporterSecret, RootSigningKey, VaultRecord, create_pairing_authorization_proposal,
    open_pairing_bootstrap, seal_pairing_bootstrap,
};
use hub_store::{
    OutboxStoreError, PairedIdentity, PairingBootstrapStage, PairingBootstrapStoreError,
    PairingCatchUpEvidence, PairingWriterAuthority, PairingWriterManifestOutcome, SenderSelector,
    SourceSelector, SourceStoreError,
};
use hub_viewbase::validate_complete_governance;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
// This real deterministic account belongs only to the current-route ingress
// case. Public bootstrap runs concurrently in this binary under MNEMONIC.
const CURRENT_ROUTE_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const FIRST_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([31; 32]);
const THIRD_ENDPOINT: IrohEndpointId = IrohEndpointId::from_bytes([33; 32]);

struct PatternEntropy(u8);

#[tokio::test]
async fn recovery_words_paired_device_is_not_admin() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    fixture.install_and_record(&app, &fixture.empty_evidence());
    app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    assert!(!app.recovery_words_available());
    assert!(matches!(
        app.reveal_recovery_words(None, 1_000, "Show your account recovery words.", || async {
            hub_app::HostConfirmation::Confirmed
        })
        .await,
        Err(hub_app::RecoveryWordsError::NotAdminDevice)
    ));
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[path = "pairing_ready/manifest_refresh_gate.rs"]
mod manifest_refresh_gate;
#[path = "pairing_ready/manifest_refresh_network.rs"]
mod manifest_refresh_network;

#[test]
fn same_account_manifest_refresh_advances_paired_writer_atomically() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    app.rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    let current_manifest_authority = app
        .current_manifest_authority(fixture.account_id())
        .unwrap();
    let current_authority = current_manifest_authority
        .governance()
        .authority_snapshot()
        .unwrap();
    let responder_route = fixture
        .first
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: fixture.account_id(),
            device_id: fixture.first.device_id(),
            device_generation: fixture.first.generation(),
            route_generation: 1,
            issued_at_ms: 1,
            expires_at_ms: 600_001,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    app.store()
        .device_routes()
        .admit(&current_authority, &responder_route, 1)
        .unwrap();
    let old_context = app
        .authorize_sync_peer(
            fixture.account_id(),
            fixture.first.device_id(),
            fixture.first.generation(),
            FIRST_ENDPOINT,
        )
        .unwrap();

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            THIRD_ENDPOINT,
            fixture
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            fixture.next_governance_height(),
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, mut refresh) = fixture.refresh(governance);
    assert_ne!(
        target.manifest_id,
        fixture.bundle.manifest.decode().unwrap().manifest_id
    );
    assert!(
        target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == third.device_id()
                && entry.device_generation == third.generation()
                && entry.signing_public_key == third.signing_key().public_key()
                && entry.encryption_public_key == third.encryption_key().public_key()
                && entry.iroh_endpoint_id == THIRD_ENDPOINT)
    );
    let mut route_card = refresh.route_card.unsigned.clone();
    route_card.route = Some(responder_route);
    refresh.route_card = fixture.first.sign_hub_card(route_card).unwrap();
    refresh.closure.route_hash = derive_manifest_refresh_route_hash(&refresh.route_card).unwrap();

    let request = fixture.same_account_manifest_refresh_request();
    let replay_request =
        fixture.same_account_manifest_refresh_request_for_manifest(target.manifest_id);
    let adopted = app
        .store()
        .adopt_same_account_manifest(&request, &refresh, 1)
        .unwrap();
    assert_eq!(adopted.manifest_id, target.manifest_id);
    assert_eq!(adopted.writer, PairingWriterManifestOutcome::Advanced);
    assert!(matches!(
        app.revalidate_sync_peer(&old_context),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::DurableGovernanceChanged
        ))
    ));
    let live = app
        .rebuild_current_account_authority(fixture.account_id())
        .unwrap();
    assert_eq!(live.manifest_id, target.manifest_id);
    assert_eq!(live.governance_frontier, adopted.governance_frontier);
    assert!(matches!(
        app.revalidate_sync_peer(&old_context),
        Err(SyncAuthorityStateError::Authorization(
            AuthorizedPeerError::CurrentManifestChanged
        ))
    ));
    app.authorize_sync_peer(
        fixture.account_id(),
        third.device_id(),
        third.generation(),
        THIRD_ENDPOINT,
    )
    .unwrap();
    assert_eq!(
        app.store()
            .adopt_same_account_manifest(&replay_request, &refresh, 1)
            .unwrap()
            .writer,
        PairingWriterManifestOutcome::AlreadyCurrent
    );
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        app.store().local_sources().append_idempotent(
            &fixture.operation(
                &fixture.second,
                fixture.bundle.manifest.decode().unwrap().manifest_id
            ),
            None,
        ),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    app.store()
        .local_sources()
        .append_idempotent(
            &fixture.operation(&fixture.second, target.manifest_id),
            None,
        )
        .unwrap();
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .rebuild_current_account_authority(fixture.account_id())
            .unwrap()
            .manifest_id,
        target.manifest_id
    );
    reopened
        .authorize_sync_peer(
            fixture.account_id(),
            third.device_id(),
            third.generation(),
            THIRD_ENDPOINT,
        )
        .unwrap();
    let ready = reopened
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(target.manifest_id)
    );
}

#[tokio::test]
async fn bound_attempt_without_journal_is_discard_required_with_or_without_main_vault() {
    for keep_vault in [false, true] {
        let fixture = Fixture::new();
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
        fixture.install_and_record(&app, &fixture.empty_evidence());
        let status = app.pairing_recovery_status().unwrap().unwrap();
        assert_eq!(status.kind, hub_app::PairingRecoveryKind::Resumable);
        std::fs::remove_file(directory.path().join("paired-identity.pending")).unwrap();
        if !keep_vault {
            let path = std::fs::read_dir(directory.path().join("vault"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .ends_with(".device.vault")
                })
                .unwrap();
            std::fs::remove_file(path).unwrap();
        }
        drop(app);
        let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let status = app.pairing_recovery_status().unwrap().unwrap();
        assert_eq!(status.session_id, fixture.transcript.offer.session_id);
        assert_eq!(status.account_id, Some(fixture.account_id()));
        assert_eq!(status.stage, Some(PairingBootstrapStage::CatchingUp));
        assert_eq!(status.kind, hub_app::PairingRecoveryKind::DiscardRequired);
        assert!(matches!(
            hub_app::PendingPairingRecovery::start(
                std::sync::Arc::clone(&app),
                hub_net::EndpointMode::LocalOnly,
                status.session_id,
                &hub_net::RelayChoice::Default,
            )
            .await,
            Err(hub_app::PairingRecoveryError::Unavailable)
        ));
    }
}

#[tokio::test]
async fn discarding_restart_never_offers_resume_with_or_without_pending_journal() {
    for keep_journal in [false, true] {
        let fixture = Fixture::new();
        let directory = tempfile::tempdir().unwrap();
        {
            let app = HubApp::open(Some(directory.path())).unwrap();
            fixture.install_and_record(&app, &fixture.empty_evidence());
            app.store()
                .request_pairing_discard(fixture.transcript.offer.session_id)
                .unwrap();
            if !keep_journal {
                std::fs::remove_file(directory.path().join("paired-identity.pending")).unwrap();
            }
        }
        let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let status = app.pairing_recovery_status().unwrap().unwrap();
        assert_eq!(status.kind, hub_app::PairingRecoveryKind::Discarding);
        assert_eq!(status.session_id, fixture.transcript.offer.session_id);
        assert!(matches!(
            hub_app::PendingPairingRecovery::start(
                std::sync::Arc::clone(&app),
                hub_net::EndpointMode::LocalOnly,
                status.session_id,
                &hub_net::RelayChoice::Default,
            )
            .await,
            Err(hub_app::PairingRecoveryError::Unavailable)
        ));
        assert!(
            app.store()
                .pairing_bootstraps()
                .get(fixture.account_id())
                .unwrap()
                .is_some()
        );
    }
}

#[tokio::test]
async fn stale_resume_session_cannot_finalize_a_different_ready_attempt() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
    fixture.install_and_record(&app, &fixture.empty_evidence());
    let session_id = fixture.transcript.offer.session_id;
    app.complete_pairing_catch_up(session_id, fixture.account_id())
        .unwrap();
    let before = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap();
    assert!(matches!(
        hub_app::PendingPairingRecovery::start(
            std::sync::Arc::clone(&app),
            hub_net::EndpointMode::LocalOnly,
            PairingSessionId::from_bytes([251; 16]),
            &hub_net::RelayChoice::Default,
        )
        .await,
        Err(hub_app::PairingRecoveryError::Unavailable)
    ));
    assert!(app.store().local_identity().unwrap().is_none());
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap(),
        before
    );
    assert_eq!(
        app.pairing_recovery_status().unwrap().unwrap().session_id,
        session_id
    );
    assert!(directory.path().join("paired-identity.pending").is_file());
    assert!(matches!(
        hub_app::PendingPairingRecovery::start(
            std::sync::Arc::clone(&app),
            hub_net::EndpointMode::LocalOnly,
            session_id,
            &hub_net::RelayChoice::Default,
        )
        .await,
        Err(hub_app::PairingRecoveryError::AlreadyReady)
    ));
    let identity = app.store().local_identity().unwrap().unwrap();
    assert_eq!(identity.account_id(), fixture.account_id());
    assert_eq!(
        identity.device_id(),
        fixture.transcript.offer.initiator_device_id
    );
    assert!(app.store().current_pairing_attempt().unwrap().is_none());
    assert!(app.pairing_recovery_status().unwrap().is_none());
    assert!(!directory.path().join("paired-identity.pending").exists());
}

#[test]
fn discard_intent_blocks_ready_publication_without_removing_imported_account_evidence() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    fixture.install_and_record(&app, &fixture.empty_evidence());
    let session = fixture.transcript.offer.session_id;
    let before = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap();
    let frontier = app
        .store()
        .governance()
        .frontier(fixture.account_id())
        .unwrap();
    assert!(
        app.complete_pairing_catch_up(
            PairingSessionId::from_bytes([250; 16]),
            fixture.account_id()
        )
        .is_err()
    );
    app.store().request_pairing_discard(session).unwrap();
    assert!(
        app.complete_pairing_catch_up(session, fixture.account_id())
            .is_err()
    );
    assert!(app.store().finalize_paired_identity(session).is_err());
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap(),
        before
    );
    assert_eq!(
        app.store()
            .governance()
            .frontier(fixture.account_id())
            .unwrap(),
        frontier
    );
    assert!(app.store().local_identity().unwrap().is_none());
}

#[test]
fn active_pairing_restart_completes_fence_cleanup_without_discarding_identity() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let session = fixture.transcript.offer.session_id;
    let (identity, vault) = {
        let app = HubApp::open(Some(directory.path())).unwrap();
        fixture.install_and_record(&app, &fixture.empty_evidence());
        let vault = app
            .store()
            .bound_pairing_identity(session)
            .unwrap()
            .unwrap()
            .device_vault()
            .clone();
        let fence = std::fs::read(directory.path().join("pairing-attempt.current")).unwrap();
        app.complete_pairing_catch_up(session, fixture.account_id())
            .unwrap();
        let identity = app.store().finalize_paired_identity(session).unwrap();
        // Simulate a crash after identity.current publication but before fence removal.
        std::fs::write(directory.path().join("pairing-attempt.current"), fence).unwrap();
        (identity, vault)
    };
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(app.store().local_identity().unwrap(), Some(identity));
    assert!(app.store().current_pairing_attempt().unwrap().is_none());
    assert!(app.pairing_recovery_status().unwrap().is_none());
    assert!(app.store().vault().contains_exact(&vault).unwrap());
    assert!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .ready
            .is_some()
    );
    assert!(app.store().request_pairing_discard(session).is_err());
}

#[test]
fn invalid_manifest_refresh_commitment_leaves_ready_state_unchanged() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);
    app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();

    let third = DeviceKeyBundle::generate(1, &mut PatternEntropy(61)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &third,
            THIRD_ENDPOINT,
            fixture
                .bundle
                .manifest
                .decode()
                .unwrap()
                .id_body
                .governance_heads
                .clone(),
            fixture.next_governance_height(),
        )
        .unwrap();
    let mut governance = fixture.governance.clone();
    governance.push(authorization);
    let (target, mut refresh) = fixture.refresh(governance);
    assert_ne!(
        target.manifest_id,
        fixture.bundle.manifest.decode().unwrap().manifest_id
    );
    assert!(
        target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| entry.device_id == third.device_id()
                && entry.device_generation == third.generation()
                && entry.signing_public_key == third.signing_key().public_key()
                && entry.encryption_public_key == third.encryption_key().public_key()
                && entry.iroh_endpoint_id == THIRD_ENDPOINT)
    );
    refresh.closure.evidence_set_hash =
        hub_core::ids::ManifestRefreshEvidenceSetHash::from_bytes([99; 32]);

    let before = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap();
    let before_frontier = app
        .store()
        .governance()
        .frontier(fixture.account_id())
        .unwrap();
    let before_checkpoint = app
        .store()
        .account_views()
        .materialize_current_checkpoint(fixture.account_id())
        .unwrap();
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        app.store().adopt_same_account_manifest(
            &fixture.same_account_manifest_refresh_request(),
            &refresh,
            1,
        ),
        Err(hub_store::SameAccountManifestAdoptionError::CommitmentMismatch)
    ));
    assert!(
        app.store()
            .manifests()
            .get(fixture.account_id(), target.manifest_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap(),
        before
    );
    assert_eq!(
        app.store()
            .governance()
            .frontier(fixture.account_id())
            .unwrap(),
        before_frontier
    );
    assert_eq!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap(),
        before_checkpoint
    );
    let ready = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap()
        .ready
        .unwrap();
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(fixture.bundle.manifest.decode().unwrap().manifest_id)
    );
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_some()
    );
}

struct Fixture {
    root: RootSigningKey,
    first: DeviceKeyBundle,
    second: DeviceKeyBundle,
    governance: Vec<GovernanceEnvelope>,
    bundle: PairingBootstrapBundle,
    /// The approver's manifest the transcript names, as the joiner verified and stored it.
    first_manifest: hub_core::manifest::DeviceManifest,
    first_endpoint: IrohEndpointId,
    second_endpoint: IrohEndpointId,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    endpoint_secret: IrohEndpointSecret,
}

impl Fixture {
    fn new() -> Self {
        let endpoint_secret = IrohEndpointSecret::from_bytes([30; 32]);
        Self::new_at(
            FIRST_ENDPOINT,
            endpoint_secret.endpoint_id(),
            endpoint_secret,
        )
    }

    fn new_at(
        first_endpoint: IrohEndpointId,
        second_endpoint: IrohEndpointId,
        endpoint_secret: IrohEndpointSecret,
    ) -> Self {
        Self::new_at_with_mnemonic(first_endpoint, second_endpoint, endpoint_secret, MNEMONIC)
    }

    fn new_at_with_mnemonic(
        first_endpoint: IrohEndpointId,
        second_endpoint: IrohEndpointId,
        endpoint_secret: IrohEndpointSecret,
        mnemonic: &str,
    ) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let first_authorization = root
            .authorize_device(
                &first,
                first_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let first_governance = vec![first_authorization.clone()];
        let first_manifest = validate_complete_governance(root.account_id(), &first_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let proof = hub_core::manifest::ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(first_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                first_governance,
            )
            .unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([33; 16]);
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                expires_at_ms: 300_000,
                initiator_endpoint_id: second_endpoint,
                initiator_device_id: second.device_id(),
                proposed_device_generation: second.generation(),
                signing_public_key: second.signing_key().public_key(),
                encryption_public_key: second.encryption_key().public_key(),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into())
                        .unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                initiator_nonce: PairingNonce::from_bytes([33; 32]),
            },
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: first_endpoint,
                approver_device_id: first.device_id(),
                approver_device_generation: first.generation(),
                approver_manifest_id: first_manifest.manifest_id,
                approver_encryption_public_key: first.encryption_key().public_key(),
                approver_route: None,
                approver_nonce: PairingNonce::from_bytes([34; 32]),
                manifest_authority:
                    hub_core::manifest_authority::ManifestAuthorityCarrier::inline_for_pairing(
                        hub_core::manifest::ManifestProofBytes::new(
                            encode_canonical_body(&proof).unwrap(),
                        )
                        .unwrap(),
                        session_id,
                        first.device_id(),
                        first.generation(),
                        hub_core::wire::Ed25519Signature::from_bytes([35; 64]),
                    )
                    .unwrap(),

                ext: Default::default(),
            },
        };
        let proposal = create_pairing_authorization_proposal(&second, &transcript, None).unwrap();
        let second_authorization = root
            .authorize_pending_device(
                &second,
                proposal.stable_device_proof.unsigned.iroh_endpoint_id,
                GovernanceRefs::new(vec![first_authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let activation = second
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: second.device_id(),
                    device_generation: second.generation(),
                    authorization_op_id: second_authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes(
                        [85; 32],
                    ),
                },
                GovernanceRefs::new(vec![second_authorization.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        let governance = vec![
            first_authorization,
            second_authorization.clone(),
            activation,
        ];
        let manifest = validate_complete_governance(root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let bundle = PairingBootstrapBundle {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id,
            transcript_digest: proposal.transcript_digest,
            authorization_operation_id: second_authorization.unsigned.governance_op_id,
            authorization_operation: second_authorization,
            source_device_id: first.device_id(),
            source_device_generation: first.generation(),
            source_endpoint_id: first_endpoint,
            source_route: None,
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: manifest.id_body.governance_heads.clone(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest))
                .expect("canonical manifest fixture"),
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            root,
            first,
            second,
            governance,
            bundle,
            first_manifest,
            first_endpoint,
            second_endpoint,
            transcript,
            proposal,
            endpoint_secret,
        }
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn same_account_manifest_refresh_request(&self) -> ManifestRefreshRequest {
        self.same_account_manifest_refresh_request_for_manifest(
            self.bundle.manifest.decode().unwrap().manifest_id,
        )
    }

    fn same_account_manifest_refresh_request_for_manifest(
        &self,
        requester_manifest_id: ManifestId,
    ) -> ManifestRefreshRequest {
        self.second
            .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                requester_account: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_account: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_endpoint_id: self.first_endpoint,
                request_nonce: hub_core::wire::ManifestRefreshRequestNonce::from_bytes([92; 32]),
                limit: 512,
            })
            .unwrap()
    }

    fn empty_evidence(&self) -> PairingCatchUpEvidence {
        self.evidence(Vec::new())
    }

    fn evidence(&self, entries: Vec<CatalogEntry>) -> PairingCatchUpEvidence {
        let request = self
            .second
            .sign_catalog_request(CatalogRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                requester_device_id: self.second.device_id(),
                requester_device_generation: self.second.generation(),
                requester_manifest_id: self.bundle.manifest.decode().unwrap().manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                request_nonce: CatalogRequestNonce::from_bytes([41; 32]),
                limit: 256,
            })
            .unwrap();
        let catalog = CatalogIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id(),
            entries: BoundedVec::new(entries.clone()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let page = self
            .first
            .sign_catalog_page(CatalogPageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: self.account_id(),
                responder_device_id: self.first.device_id(),
                responder_device_generation: self.first.generation(),
                responder_manifest_id: self.bundle.manifest.decode().unwrap().manifest_id,
                initiator_endpoint_id: self.second_endpoint,
                responder_endpoint_id: self.first_endpoint,
                catalog_id: derive_catalog_id(&catalog).unwrap(),
                page_index: 0,
                entries: BoundedVec::new(entries).unwrap(),
                manifests: BoundedVec::new(Vec::new()).unwrap(),
                hub_cards: BoundedVec::new(Vec::new()).unwrap(),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                next_cursor: None,
                next_manifest_cursor: None,
                next_hub_card_cursor: None,
                complete: true,
            })
            .unwrap();
        PairingCatchUpEvidence {
            version: WireVersion::new(),
            request,
            pages: vec![page],
        }
    }

    fn install_and_record(&self, app: &HubApp, evidence: &PairingCatchUpEvidence) {
        let vault = VaultRecord::seal_device_windows(
            self.account_id(),
            &self.second,
            &self.endpoint_secret,
            &mut PatternEntropy(39),
        )
        .unwrap();
        let paired = PairedIdentity::new_with_verified_approver_manifest(
            vault,
            self.transcript.clone(),
            self.proposal.clone(),
            self.first_manifest.clone(),
        )
        .unwrap();
        app.store()
            .begin_pairing_attempt(paired.transcript().offer.session_id)
            .unwrap();
        app.store().bind_pairing_attempt(&paired).unwrap();
        app.store().stage_paired_identity(&paired).unwrap();
        let session = PairingSessionSecret::from_bytes([36; 32]);
        let exporter = PairingExporterSecret::try_from_bytes([37; 32]).unwrap();
        let envelope = seal_pairing_bootstrap(
            &session,
            &exporter,
            &self.transcript,
            &self.bundle,
            &mut PatternEntropy(38),
        )
        .unwrap();
        let opened = open_pairing_bootstrap(
            self.second.encryption_key(),
            &session,
            &exporter,
            &self.transcript,
            &envelope,
        )
        .unwrap();
        app.store()
            .pairing_bootstraps()
            .install_opened_for_pending_identity(&opened, &self.governance)
            .unwrap();
        app.store()
            .pairing_catch_up()
            .record(self.transcript.offer.session_id, evidence)
            .unwrap();
    }

    fn operation(
        &self,
        device: &DeviceKeyBundle,
        manifest_id: ManifestId,
    ) -> hub_core::governance::SignedOp {
        let scope_id = derive_scope_id(&ScopeIdBody::account(self.account_id())).unwrap();
        let document_id = derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        })
        .unwrap();
        let id_body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: self.account_id(),
            scope_id,
            document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            source_seq: 1,
            previous_operation_id: None,
            created_at_ms: 1,
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(vec![1]).unwrap(),
        };
        let operation = device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&id_body).unwrap(),
                id_body,
            })
            .unwrap();
        operation.clone()
    }

    fn next_governance_height(&self) -> u64 {
        let complete = validate_complete_governance(self.account_id(), &self.governance).unwrap();
        assert!(complete.reduction().rejected.is_empty());
        complete
            .reduction()
            .accepted
            .iter()
            .map(|node| node.logical_height)
            .max()
            .unwrap()
            .checked_add(1)
            .unwrap()
    }

    fn refresh(
        &self,
        mut governance: Vec<GovernanceEnvelope>,
    ) -> (
        hub_core::manifest::DeviceManifest,
        AssembledManifestRefreshClosure,
    ) {
        let complete = validate_complete_governance(self.account_id(), &governance).unwrap();
        assert!(
            complete.reduction().rejected.is_empty(),
            "refresh fixture must be a valid closed DAG"
        );
        let target = complete.authority_snapshot().unwrap().manifest().clone();
        let signer = target
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == self.first.device_id())
            .unwrap();
        let route_card = self
            .first
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.first.device_id(),
                signer_device_generation: self.first.generation(),
                signer_public_key: self.first.signing_key().public_key(),
                iroh_endpoint_id: signer.iroh_endpoint_id,
                route: None,
                manifest_id: target.manifest_id,
                manifest_generation: target.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap();
        governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let evidence = ManifestRefreshEvidenceSetHashBody::new(
            self.account_id(),
            governance
                .iter()
                .map(|envelope| ManifestRefreshEvidenceEntry {
                    governance_op_id: envelope.unsigned.governance_op_id,
                    envelope_digest: derive_manifest_refresh_envelope_digest(envelope).unwrap(),
                })
                .collect(),
        )
        .unwrap();
        let refresh = AssembledManifestRefreshClosure {
            closure: ManifestRefreshClosureIdBody {
                version: WireVersion::new(),
                responder_account: self.account_id(),
                target_manifest_id: target.manifest_id,
                target_governance_heads: target.id_body.governance_heads.clone(),
                evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence).unwrap(),
                route_hash: derive_manifest_refresh_route_hash(&route_card).unwrap(),
                record_count: governance.len() as u64,
            },
            envelopes: hub_core::bounded::BoundedVec::new(governance).unwrap(),
            route_card,
        };
        (target, refresh)
    }
}

#[test]
fn exact_catalog_publishes_ready_and_only_enables_paired_writer() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let evidence = fixture.empty_evidence();
    fixture.install_and_record(&app, &evidence);

    let checkpoint = app
        .complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
        .unwrap();
    assert_eq!(
        app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
            .unwrap(),
        checkpoint
    );
    let snapshot = app
        .store()
        .pairing_bootstraps()
        .get(fixture.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.stage, PairingBootstrapStage::Ready);
    let ready = snapshot.ready.unwrap();
    assert_eq!(ready.writer_device_id, fixture.second.device_id());
    assert_eq!(
        ready.ready_manifest_id,
        fixture.bundle.manifest.decode().unwrap().manifest_id
    );
    assert_eq!(
        ready.writer_authority,
        PairingWriterAuthority::Enabled(fixture.bundle.manifest.decode().unwrap().manifest_id)
    );
    let view_root = app
        .store()
        .account_views()
        .current_view(fixture.account_id())
        .unwrap()
        .unwrap()
        .state()
        .view_root;
    assert_eq!(ready.view_root, view_root);
    drop(app);

    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_some()
    );

    let wrong_device = fixture.operation(
        &fixture.first,
        fixture.bundle.manifest.decode().unwrap().manifest_id,
    );
    assert!(matches!(
        app.store()
            .local_sources()
            .append_idempotent(&wrong_device, None),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    let wrong_manifest = fixture.operation(&fixture.second, ManifestId::from_bytes([90; 32]));
    assert!(matches!(
        app.store()
            .local_sources()
            .append_idempotent(&wrong_manifest, None),
        Err(SourceStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));
    assert!(matches!(
        app.store().outbox().enqueue_new(
            SenderSelector {
                account_id: fixture.account_id(),
                device_id: fixture.first.device_id(),
                device_generation: fixture.first.generation(),
            },
            AccountId::from_bytes([80; 32]),
            &mut PatternEntropy(81),
            |_, _| -> Result<hub_core::packet::PacketEnvelope, hub_crypto::CryptoError> {
                panic!("wrong writer must fail before allocation")
            },
        ),
        Err(OutboxStoreError::PairingBootstrap(
            PairingBootstrapStoreError::WriterUnauthorized
        ))
    ));

    let accepted = fixture.operation(
        &fixture.second,
        fixture.bundle.manifest.decode().unwrap().manifest_id,
    );
    app.store()
        .local_sources()
        .append_idempotent(&accepted, None)
        .unwrap();
    let selector = SourceSelector {
        account_id: fixture.account_id(),
        device_id: fixture.second.device_id(),
        device_generation: fixture.second.generation(),
    };
    assert_eq!(
        app.store()
            .local_sources()
            .load_chain(selector)
            .unwrap()
            .len(),
        1
    );
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        reopened
            .store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::Ready
    );
}

#[test]
fn missing_document_head_keeps_writer_catching_up_without_checkpoint() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let scope_id = derive_scope_id(&ScopeIdBody::account(fixture.account_id())).unwrap();
    let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
        version: WireVersion::new(),
        scope_id,
        document_kind: DocumentKind::ACCOUNT_CORE,
        partition: 0,
        generation: 1,
    });
    let evidence = fixture.evidence(vec![CatalogEntry {
        version: WireVersion::new(),
        document_id: descriptor.derive_document_id().unwrap(),
        descriptor,
        heads: SyncHeads::new(vec![[40; 32]]).unwrap(),
    }]);
    fixture.install_and_record(&app, &evidence);

    assert!(
        app.complete_pairing_catch_up(fixture.transcript.offer.session_id, fixture.account_id())
            .is_err()
    );
    assert_eq!(
        app.store()
            .pairing_bootstraps()
            .get(fixture.account_id())
            .unwrap()
            .unwrap()
            .stage,
        PairingBootstrapStage::CatchingUp
    );
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(fixture.account_id())
            .unwrap()
            .is_none()
    );
}
