use std::sync::Arc;

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        derive_account_governance_closure_id,
    },
    codec::decode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    manifest::{DeviceManifest, ManifestGovernanceProof},
    pairing::derive_pairing_transcript_digest,
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapDocuments,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::IrohEndpointSecret;
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, PairingClient,
    PairingGovernanceProvider, PairingHandler,
};
use hub_store::{PairingBootstrapStage, Store};
use hub_viewbase::validate_complete_governance;

use super::{FixedClock, Fixture, PairingNow, PatternEntropy};
use crate::PairingConfirmationService;

struct FailOnceEntropy {
    value: u8,
    calls: usize,
    fail_at: usize,
}

impl hub_crypto::EntropySource for FailOnceEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
        let call = self.calls;
        self.calls += 1;
        if call == self.fail_at {
            return Err(hub_crypto::EntropyError::Unavailable);
        }
        destination.fill(self.value);
        self.value = self.value.wrapping_add(1);
        Ok(())
    }
}

struct GovernanceProvider<'device> {
    approver: &'device hub_crypto::DeviceKeyBundle,
    manifest: DeviceManifest,
    governance: Vec<GovernanceEnvelope>,
    tamper_signature: bool,
    activation_store: Option<Arc<Store>>,
}

impl PairingGovernanceProvider for GovernanceProvider<'_> {
    async fn accept_activation(&self, activation: &GovernanceEnvelope) -> bool {
        self.activation_store.as_ref().is_some_and(|store| {
            crate::pairing_activation::accept_pairing_activation(store, activation).is_ok()
        })
    }

    async fn governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Option<Vec<AccountGovernancePage>> {
        let mut governance = self.governance.clone();
        governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let evidence = AccountGovernanceEvidenceSetBody::from_envelopes(
            request.unsigned.account_id,
            &governance,
        )
        .ok()?;
        let closure = AccountGovernanceClosureBody::from_evidence(
            request.unsigned.account_id,
            request.unsigned.target_manifest_id,
            request.unsigned.target_heads.clone(),
            request.unsigned.bootstrap_hash,
            &evidence,
        )
        .ok()?;
        let mut page = self
            .approver
            .sign_account_governance_page(AccountGovernancePageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                account_id: request.unsigned.account_id,
                target_manifest_id: request.unsigned.target_manifest_id,
                target_heads: request.unsigned.target_heads.clone(),
                bootstrap_hash: request.unsigned.bootstrap_hash,
                responder_device_id: self.approver.device_id(),
                responder_device_generation: self.approver.generation(),
                responder_manifest_id: self.manifest.manifest_id,
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                closure_id: derive_account_governance_closure_id(&closure).ok()?,
                closure,
                page_index: 0,
                envelopes: AccountGovernancePageEnvelopes::new(governance).ok()?,
                next_cursor: None,
                complete: true,
            })
            .ok()?;
        if self.tamper_signature {
            let mut signature = *page.responder_signature.as_bytes();
            signature[0] ^= 1;
            page.responder_signature = Ed25519Signature::from_bytes(signature);
        }
        Some(vec![page])
    }
}

#[tokio::test]
async fn production_bootstrap_retries_before_and_after_install_then_survives_restart() {
    bootstrap_crash_retry().await;
}

async fn bootstrap_crash_retry() {
    let fixture = Fixture::new();
    let (bundle, governance) = bootstrap_bundle(&fixture);
    assert_eq!(
        bundle
            .manifest
            .decode()
            .unwrap()
            .id_body
            .active_devices
            .len(),
        1
    );
    let approver_directory = tempfile::tempdir().unwrap();
    let activation_store = Arc::new(Store::open(Some(approver_directory.path())).unwrap());
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&bundle.manifest.decode().unwrap(), &governance)
        .unwrap();
    activation_store
        .merge_governance_with_manifest(
            &governance,
            &catalog
                .validated_manifest(bundle.manifest.decode().unwrap().manifest_id)
                .unwrap(),
        )
        .unwrap();
    let governance_len = governance.len();
    let account_id = bundle.manifest.decode().unwrap().id_body.account_id;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    // The joiner signs its initial route at the pairing wall clock, which must be nonzero.
    let clock = FixedClock::new(PairingNow::new(1, 0));
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        FailOnceEntropy {
            value: 80,
            calls: 0,
            fail_at: 3,
        },
        clock.clone(),
        Arc::clone(&store),
    );
    let mut bootstrap_installs = service.subscribe_bootstrap_installs();
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();

    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service.clone()))
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let pairing = PairingClient::new();

    pairing
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
        )
        .await
        .unwrap();
    let proposal = pairing
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    let target = bundle.authorized_target().unwrap();
    assert_eq!(
        proposal
            .proposal()
            .stable_device_proof
            .unsigned
            .iroh_endpoint_id,
        target.iroh_endpoint_id
    );
    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms + 1,
        hub_core::limits::PAIRING_SESSION_CONTROL_TTL_MS + 1,
    ));

    let tampered = GovernanceProvider {
        approver: &fixture.approver,
        manifest: bundle.manifest.decode().unwrap(),
        governance: governance.clone(),
        tamper_signature: true,
        activation_store: Some(Arc::clone(&activation_store)),
    };
    assert!(
        pairing
            .bootstrap(
                &client,
                router.endpoint().addr(),
                &fixture.transcript,
                &fixture.session_secret(),
                &bundle,
                fixture.approver.encryption_key(),
                &mut PatternEntropy(100),
                &tampered,
            )
            .await
            .is_err()
    );
    super::take_eventually(&service, fixture.session_id()).await;
    assert!(
        store
            .pairing_bootstraps()
            .get(account_id)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        bootstrap_installs.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    let provider = GovernanceProvider {
        approver: &fixture.approver,
        manifest: bundle.manifest.decode().unwrap(),
        governance,
        tamper_signature: false,
        activation_store: Some(Arc::clone(&activation_store)),
    };
    assert!(
        pairing
            .bootstrap(
                &client,
                router.endpoint().addr(),
                &fixture.transcript,
                &fixture.session_secret(),
                &bundle,
                fixture.approver.encryption_key(),
                &mut PatternEntropy(110),
                &provider,
            )
            .await
            .is_err()
    );

    wait_for_installed_retry(&service, fixture.session_id()).await;
    let installed = store.pairing_bootstraps().get(account_id).unwrap().unwrap();
    assert_eq!(installed.stage, PairingBootstrapStage::CatchingUp);
    assert_eq!(installed.bundle, bundle);
    assert!(matches!(
        bootstrap_installs.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    pairing
        .bootstrap(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            &bundle,
            fixture.approver.encryption_key(),
            &mut PatternEntropy(120),
            &provider,
        )
        .await
        .unwrap();

    let install_event =
        tokio::time::timeout(std::time::Duration::from_secs(1), bootstrap_installs.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(install_event.account_id, account_id);
    assert_eq!(install_event.transcript, fixture.transcript);
    assert_eq!(
        install_event
            .authority
            .manifest()
            .id_body
            .active_devices
            .len(),
        2
    );
    assert_eq!(
        install_event.authority.operations().len(),
        governance_len + 1
    );
    let local_activation = crate::pairing_activation::activate_installed_pairing(
        &store,
        account_id,
        &fixture.initiator,
    )
    .unwrap()
    .0;
    assert_eq!(
        activation_store
            .governance()
            .get(account_id, local_activation.unsigned.governance_op_id)
            .unwrap(),
        Some(local_activation)
    );

    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        bootstrap_installs.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    client.close().await;
    router.shutdown().await.unwrap();
    drop(router);
    drop(service);
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    let restarted = reopened
        .pairing_bootstraps()
        .get(account_id)
        .unwrap()
        .unwrap();
    assert_eq!(restarted.stage, PairingBootstrapStage::CatchingUp);
    assert_eq!(restarted.bundle, installed.bundle);
}

/// SW-17: a slow approver's bootstrap arrives after the joiner already installed one for the same
/// authorization (through pairing recovery, while the approver was slow), and the two bundles
/// differ. The joiner holds that device, so it confirms the delivery instead of failing it.
#[tokio::test]
async fn a_late_bootstrap_for_an_authorization_already_installed_is_confirmed() {
    let fixture = Fixture::new();
    let (bundle, governance) = bootstrap_bundle(&fixture);
    let account_id = bundle.manifest.decode().unwrap().id_body.account_id;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let clock = FixedClock::new(PairingNow::new(1, 0));
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        // The confirmation of the first delivery fails after its install.
        FailOnceEntropy {
            value: 80,
            calls: 0,
            fail_at: 2,
        },
        clock,
        Arc::clone(&store),
    );
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, PairingHandler::new(service.clone()))
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let pairing = PairingClient::new();
    pairing
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
        )
        .await
        .unwrap();
    pairing
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    let approver_directory = tempfile::tempdir().unwrap();
    let activation_store = Arc::new(Store::open(Some(approver_directory.path())).unwrap());
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&bundle.manifest.decode().unwrap(), &governance)
        .unwrap();
    activation_store
        .merge_governance_with_manifest(
            &governance,
            &catalog
                .validated_manifest(bundle.manifest.decode().unwrap().manifest_id)
                .unwrap(),
        )
        .unwrap();
    let provider = GovernanceProvider {
        approver: &fixture.approver,
        manifest: bundle.manifest.decode().unwrap(),
        governance,
        tamper_signature: false,
        activation_store: Some(Arc::clone(&activation_store)),
    };

    // The joiner installs one bundle for the authorization.
    assert!(
        pairing
            .bootstrap(
                &client,
                router.endpoint().addr(),
                &fixture.transcript,
                &fixture.session_secret(),
                &bundle,
                fixture.approver.encryption_key(),
                &mut PatternEntropy(100),
                &provider,
            )
            .await
            .is_err()
    );
    wait_for_installed_retry(&service, fixture.session_id()).await;
    let installed_activation = crate::pairing_activation::activate_installed_pairing(
        &store,
        account_id,
        &fixture.initiator,
    )
    .unwrap()
    .0;
    let installed_payload: hub_core::governance::DeviceActivatedPayload = decode_canonical_body(
        installed_activation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .unwrap();
    assert_eq!(
        installed_payload.bootstrap_hash,
        hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&bundle).unwrap()
    );

    // The approver's own bundle for the same authorization comes late, and is another bundle.
    let mut late = bundle.clone();
    late.catch_up.document_catalog_page_records = 128;
    late.validate_for_transcript(&fixture.transcript).unwrap();
    assert_ne!(
        hub_core::pairing_bootstrap::derive_pairing_bootstrap_hash(&late).unwrap(),
        installed_payload.bootstrap_hash
    );
    pairing
        .bootstrap(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            &late,
            fixture.approver.encryption_key(),
            &mut PatternEntropy(110),
            &provider,
        )
        .await
        .expect("the joiner already holds the device this bootstrap authorizes");
    assert_eq!(
        store
            .pairing_bootstraps()
            .get(account_id)
            .unwrap()
            .unwrap()
            .bundle,
        bundle
    );

    assert_eq!(
        crate::pairing_activation::activate_installed_pairing(
            &store,
            account_id,
            &fixture.initiator
        )
        .unwrap()
        .0,
        installed_activation
    );
    assert_eq!(
        activation_store
            .governance()
            .get(account_id, installed_activation.unsigned.governance_op_id)
            .unwrap(),
        Some(installed_activation.clone())
    );

    // A same-key descendant is valid root evidence but not the selected authorization.
    let current =
        crate::pairing_authorization::load_current_governance(&activation_store, account_id)
            .unwrap();
    let descendant = fixture
        .root
        .authorize_pending_device_payload(
            bundle.authorized_target().unwrap(),
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            3,
        )
        .unwrap();
    activation_store
        .governance()
        .append(&descendant, current.frontier())
        .unwrap();
    let mut wrong_selected = installed_payload;
    wrong_selected.authorization_op_id = descendant.unsigned.governance_op_id;
    let non_selected = fixture
        .initiator
        .signing_key()
        .activate_device(
            wrong_selected,
            GovernanceRefs::new(vec![descendant.unsigned.governance_op_id]).unwrap(),
            4,
        )
        .unwrap();
    assert!(
        crate::pairing_activation::accept_pairing_activation(&activation_store, &non_selected)
            .is_err()
    );
    assert_eq!(
        activation_store.governance().frontier(account_id).unwrap(),
        vec![descendant.unsigned.governance_op_id]
    );

    // Replay of the genuinely installed activation cannot bypass a later freeze.
    let freeze = fixture
        .root
        .revoke_device(
            fixture.initiator.device_id(),
            fixture.initiator.generation(),
            0,
            None,
            GovernanceRefs::new(vec![descendant.unsigned.governance_op_id]).unwrap(),
            4,
        )
        .unwrap();
    activation_store
        .governance()
        .append(&freeze, &[descendant.unsigned.governance_op_id])
        .unwrap();
    assert!(
        crate::pairing_activation::accept_pairing_activation(
            &activation_store,
            &installed_activation
        )
        .is_err()
    );
    assert_eq!(
        activation_store.governance().frontier(account_id).unwrap(),
        vec![freeze.unsigned.governance_op_id]
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

async fn wait_for_installed_retry<E, C>(
    service: &PairingConfirmationService<E, C>,
    session_id: hub_core::ids::PairingSessionId,
) where
    E: hub_crypto::EntropySource,
    C: super::PairingClock,
{
    for _ in 0..50 {
        if service
            .state
            .lock()
            .unwrap()
            .installed_bootstraps
            .contains_key(&session_id)
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    panic!("installed bootstrap retry handoff was not produced");
}

fn bootstrap_bundle(fixture: &Fixture) -> (PairingBootstrapBundle, Vec<GovernanceEnvelope>) {
    let proof = decode_canonical_body::<ManifestGovernanceProof>(
        fixture
            .transcript
            .challenge
            .manifest_authority
            .inline_manifest_proof
            .as_ref()
            .unwrap()
            .as_slice(),
    )
    .unwrap();
    let authorize_approver = proof.governance_operations.as_slice()[0].clone();
    let authorization = fixture
        .root
        .authorize_pending_device(
            &fixture.initiator,
            fixture.transcript.offer.initiator_endpoint_id,
            GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let governance = vec![authorize_approver, authorization.clone()];
    let complete = validate_complete_governance(fixture.root.account_id(), &governance).unwrap();
    assert!(
        complete.reduction().rejected.is_empty(),
        "governance rejected: {:?}",
        complete.reduction().rejected
    );
    let manifest = complete.authority_snapshot().unwrap().manifest().clone();
    let bundle = PairingBootstrapBundle {
        ext: Default::default(),
        version: WireVersion::new(),
        session_id: fixture.session_id(),
        transcript_digest: derive_pairing_transcript_digest(&fixture.transcript).unwrap(),
        authorization_operation_id: authorization.unsigned.governance_op_id,
        authorization_operation: authorization,
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        source_device_id: fixture.transcript.challenge.approver_device_id,
        source_device_generation: fixture.transcript.challenge.approver_device_generation,
        source_endpoint_id: fixture.transcript.challenge.approver_endpoint_id,
        source_route: None,
        account_route: None,
        catch_up: PairingBootstrapCatchUpPlan {
            governance_heads: manifest.id_body.governance_heads.clone(),
            governance_page_records: 512,
            document_catalog_page_records: 256,
            require_complete_governance: true,
            require_complete_document_catalog: true,
        },
        document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
    };
    bundle.validate_for_transcript(&fixture.transcript).unwrap();
    (bundle, governance)
}
