use std::sync::Arc;

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        derive_account_governance_closure_id,
    },
    codec::decode_canonical_body,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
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
    governance: Vec<RootGovernanceEnvelope>,
    tamper_signature: bool,
    activation_store: Option<Arc<Store>>,
}

impl PairingGovernanceProvider for GovernanceProvider<'_> {
    async fn accept_activation(&self, activation: &RootGovernanceEnvelope) -> bool {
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
    bootstrap_crash_retry(false).await;
}

#[tokio::test]
async fn pending_pairing_activates_only_after_durable_install_and_retries_exact_activation() {
    bootstrap_crash_retry(true).await;
}

async fn bootstrap_crash_retry(pending: bool) {
    let fixture = Fixture::new();
    let (mut bundle, mut governance) = bootstrap_bundle(&fixture);
    if pending {
        let legacy = bundle.authorization_operation.clone();
        let payload = bundle.authorized_target().unwrap();
        let authorization = fixture
            .root
            .authorize_pending_device_payload(
                payload,
                legacy.unsigned.id_body.parents.clone(),
                legacy.unsigned.id_body.logical_height,
            )
            .unwrap();
        governance
            .retain(|node| node.unsigned.governance_op_id != legacy.unsigned.governance_op_id);
        governance.push(authorization.clone());
        bundle.authorization_operation_id = authorization.unsigned.governance_op_id;
        bundle.authorization_operation = authorization;
        bundle.manifest = validate_complete_governance(fixture.root.account_id(), &governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        bundle.catch_up.governance_heads = bundle.manifest.id_body.governance_heads.clone();
        assert_eq!(bundle.manifest.id_body.active_devices.len(), 1);
    }
    let approver_directory = tempfile::tempdir().unwrap();
    let activation_store = Arc::new(Store::open(Some(approver_directory.path())).unwrap());
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&bundle.manifest, &governance)
        .unwrap();
    activation_store
        .merge_governance_with_manifest(
            &governance,
            &catalog
                .validated_manifest(bundle.manifest.manifest_id)
                .unwrap(),
        )
        .unwrap();
    let governance_len = governance.len();
    let account_id = bundle.manifest.id_body.account_id;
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
        manifest: bundle.manifest.clone(),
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
        manifest: bundle.manifest.clone(),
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
    if pending {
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
        .0
        .unwrap();
        assert_eq!(
            activation_store
                .governance()
                .get(account_id, local_activation.unsigned.governance_op_id)
                .unwrap(),
            Some(local_activation)
        );
    } else {
        assert_eq!(install_event.authority.manifest(), &bundle.manifest);
        assert_eq!(install_event.authority.operations().len(), governance_len);
    }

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
    let account_id = bundle.manifest.id_body.account_id;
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
    let provider = GovernanceProvider {
        approver: &fixture.approver,
        manifest: bundle.manifest.clone(),
        governance,
        tamper_signature: false,
        activation_store: None,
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

    // The approver's own bundle for the same authorization comes late, and is another bundle.
    let mut late = bundle.clone();
    late.catch_up.document_catalog_page_records = 128;
    late.validate_for_transcript(&fixture.transcript).unwrap();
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

fn bootstrap_bundle(fixture: &Fixture) -> (PairingBootstrapBundle, Vec<RootGovernanceEnvelope>) {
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
        .authorize_device(
            &fixture.initiator,
            fixture.transcript.offer.initiator_endpoint_id,
            proof.manifest.id_body.mailbox_inbox_id,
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
        version: WireVersion::new(),
        session_id: fixture.session_id(),
        transcript_digest: derive_pairing_transcript_digest(&fixture.transcript).unwrap(),
        authorization_operation_id: authorization.unsigned.governance_op_id,
        authorization_operation: authorization,
        manifest: manifest.clone(),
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
