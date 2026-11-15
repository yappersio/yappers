#[path = "support/pairing_activation.rs"]
mod pairing_activation;
use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        AccountGovernanceRequestUnsigned, AccountGovernanceTargetHeads,
        derive_account_governance_closure_id,
    },
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{GovernanceOpId, IrohEndpointId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, GovernanceProofOperations,
        ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes, derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingAuthorizationRequest,
        PairingComparisonCommit, PairingComparisonConfirm, PairingComparisonReveal,
        PairingDirectAddresses, PairingPreAuthorizationTranscript, PairingRelayUrls,
        PairingSessionOffer, PairingSessionSecret, derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapConfirmation,
        PairingBootstrapDocuments, PairingBootstrapEnvelope,
    },
    wire::{AccountGovernanceRequestNonce, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, OpenedPairingBootstrap,
    PairingExporterSecret, RootSigningKey, open_pairing_bootstrap,
    seal_pairing_bootstrap_confirmation, verify_account_governance_pages,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    PairingBootstrapDelivery, PairingBootstrapService, PairingClient, PairingClientError,
    PairingComparisonAnswer, PairingGovernanceProvider, PairingHandler, PairingResponseDelivery,
    PairingService, PairingServiceError, PreparedPairingBootstrap, PreparedPairingResponse,
};
use iroh::SecretKey;
use tokio::sync::Mutex;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SESSION_SECRET: [u8; 32] = [70; 32];

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

struct BootstrapPending {
    transcript: PairingPreAuthorizationTranscript,
    exporter: PairingExporterSecret,
    opened: OpenedPairingBootstrap,
    request: AccountGovernanceRequest,
}

struct BootstrapService {
    initiator: Arc<DeviceKeyBundle>,
    transcript: PairingPreAuthorizationTranscript,
    entropy: Mutex<PatternEntropy>,
    finished: Arc<AtomicBool>,
    delivery: Arc<AtomicU8>,
    tamper_confirmation: bool,
}

impl fmt::Debug for BootstrapService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BootstrapService")
            .finish_non_exhaustive()
    }
}

impl PairingService for BootstrapService {
    type Pending = ();
    type PreAuthorizationAdmission = ();
    type ComparisonPending = ();

    async fn admit_pre_authorization(
        &self,
        _peer: AuthenticatedTransportPeer,
        _transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self::PreAuthorizationAdmission, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn abort_pre_authorization(&self, (): Self::PreAuthorizationAdmission) {}

    async fn prepare(
        &self,
        (): Self::PreAuthorizationAdmission,
        _peer: AuthenticatedTransportPeer,
        _transcript: PairingPreAuthorizationTranscript,
        _authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
        _exporter_secret: PairingExporterSecret,
        _approver_confirmation: hub_core::pairing::PairingConfirmation,
    ) -> Result<PreparedPairingResponse<Self::Pending>, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn finalize(
        &self,
        (): Self::Pending,
        _delivery: PairingResponseDelivery,
    ) -> Result<(), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn authorization_proposal(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: PairingAuthorizationRequest,
    ) -> Result<PairingAuthorizationProposal, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn device_limit_reached(&self, _peer: AuthenticatedTransportPeer) {}

    async fn comparison_transcript(
        &self,
        _peer: AuthenticatedTransportPeer,
        _session_id: PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn begin_comparison(
        &self,
        _peer: AuthenticatedTransportPeer,
        _commit: PairingComparisonCommit,
        _exporter: PairingExporterSecret,
    ) -> Result<(PairingComparisonReveal, Self::ComparisonPending), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn finish_comparison(
        &self,
        (): Self::ComparisonPending,
        _approver_reveal: PairingComparisonReveal,
    ) -> Result<(), PairingServiceError> {
        Ok(())
    }

    fn abort_comparison(&self, (): Self::ComparisonPending) {}

    async fn confirm_comparison(
        &self,
        _peer: AuthenticatedTransportPeer,
        _confirm: PairingComparisonConfirm,
    ) -> Result<PairingComparisonAnswer, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn comparison_ended_by_peer(&self, _peer: AuthenticatedTransportPeer) {}
}

impl PairingBootstrapService for BootstrapService {
    type BootstrapPending = BootstrapPending;

    async fn bootstrap_transcript(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
        if peer.endpoint_id() != self.transcript.challenge.approver_endpoint_id
            || session_id != self.transcript.offer.session_id
        {
            return Err(PairingServiceError::Rejected);
        }
        Ok(self.transcript.clone())
    }

    async fn prepare_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter: PairingExporterSecret,
        envelope: PairingBootstrapEnvelope,
    ) -> Result<PreparedPairingBootstrap<Self::BootstrapPending>, PairingServiceError> {
        if peer.endpoint_id() != transcript.challenge.approver_endpoint_id
            || transcript != self.transcript
        {
            return Err(PairingServiceError::Rejected);
        }
        let secret = PairingSessionSecret::from_bytes(SESSION_SECRET);
        let opened = open_pairing_bootstrap(
            self.initiator.encryption_key(),
            &secret,
            &exporter,
            &transcript,
            &envelope,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        let bundle = opened.bundle().clone();
        let target_heads = AccountGovernanceTargetHeads::new(
            bundle.catch_up.governance_heads.clone().into_inner(),
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        let request = self
            .initiator
            .sign_account_governance_request(AccountGovernanceRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: bundle.manifest.decode().unwrap().id_body.account_id,
                target_manifest_id: bundle.manifest.decode().unwrap().manifest_id,
                target_heads,
                bootstrap_hash: envelope.bootstrap_hash,
                requester_device_id: self.initiator.device_id(),
                requester_device_generation: self.initiator.generation(),
                requester_manifest_id: bundle.manifest.decode().unwrap().manifest_id,
                initiator_endpoint_id: transcript.offer.initiator_endpoint_id,
                responder_endpoint_id: transcript.challenge.approver_endpoint_id,
                request_nonce: AccountGovernanceRequestNonce::from_bytes([81; 32]),
                limit: bundle.catch_up.governance_page_records,
            })
            .map_err(|_| PairingServiceError::Rejected)?;
        Ok(PreparedPairingBootstrap::new(
            request.clone(),
            bundle,
            BootstrapPending {
                transcript,
                exporter,
                opened,
                request,
            },
        ))
    }

    async fn verify_bootstrap_pages(
        &self,
        pending: &mut Self::BootstrapPending,
        pages: Vec<AccountGovernancePage>,
    ) -> Result<(), PairingServiceError> {
        verify_account_governance_pages(&pending.opened, &pending.request, &pages)
            .map_err(|_| PairingServiceError::Rejected)?;
        Ok(())
    }

    async fn prepare_bootstrap_confirmation(
        &self,
        pending: &mut Self::BootstrapPending,
    ) -> Result<PairingBootstrapConfirmation, PairingServiceError> {
        if !self.finished.load(Ordering::SeqCst) {
            return Err(PairingServiceError::Rejected);
        }
        let mut entropy = self.entropy.lock().await;
        let mut confirmation = seal_pairing_bootstrap_confirmation(
            &PairingSessionSecret::from_bytes(SESSION_SECRET),
            &pending.exporter,
            &pending.transcript,
            &pending.opened,
            &pairing_activation::pairing_activation(&self.initiator, pending.opened.bundle(), 2),
            &mut *entropy,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        if self.tamper_confirmation {
            confirmation.bootstrap_hash =
                hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([99; 32]);
        }
        Ok(confirmation)
    }

    async fn install_bootstrap(
        &self,
        _pending: &mut Self::BootstrapPending,
    ) -> Result<(), PairingServiceError> {
        self.finished.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn finalize_bootstrap(
        &self,
        _pending: Self::BootstrapPending,
        delivery: PairingBootstrapDelivery,
    ) {
        self.delivery.store(
            match delivery {
                PairingBootstrapDelivery::FailedBeforeInstall => 1,
                PairingBootstrapDelivery::FailedAfterInstall => 2,
                PairingBootstrapDelivery::Acknowledged => 3,
            },
            Ordering::SeqCst,
        );
    }
}

struct GovernanceProvider {
    approver: Arc<DeviceKeyBundle>,
    manifest: DeviceManifest,
    governance: Vec<GovernanceEnvelope>,
    reject: bool,
}

impl PairingGovernanceProvider for GovernanceProvider {
    async fn accept_activation(&self, _activation: &GovernanceEnvelope) -> bool {
        true
    }

    async fn governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Option<Vec<AccountGovernancePage>> {
        if self.reject {
            return None;
        }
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
        let page = self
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
        Some(vec![page])
    }
}

#[tokio::test]
async fn two_node_pairing_bootstrap_completes_verified_governance_exchange() {
    let fixture = Fixture::new();
    let finished = Arc::new(AtomicBool::new(false));
    let delivery = Arc::new(AtomicU8::new(0));
    let router = fixture
        .spawn_server(Arc::clone(&finished), Arc::clone(&delivery), false)
        .await;
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    PairingClient::new()
        .bootstrap(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &PairingSessionSecret::from_bytes(SESSION_SECRET),
            &fixture.bundle,
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
            &fixture.provider(false),
        )
        .await
        .unwrap();

    assert!(finished.load(Ordering::SeqCst));
    tokio::time::timeout(Duration::from_secs(2), async {
        while delivery.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(delivery.load(Ordering::SeqCst), 3);
    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_rejection_aborts_server_bootstrap() {
    let fixture = Fixture::new();
    let finished = Arc::new(AtomicBool::new(false));
    let delivery = Arc::new(AtomicU8::new(0));
    let router = fixture
        .spawn_server(Arc::clone(&finished), Arc::clone(&delivery), false)
        .await;
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = PairingClient::new()
        .bootstrap(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &PairingSessionSecret::from_bytes(SESSION_SECRET),
            &fixture.bundle,
            fixture.approver.encryption_key(),
            &mut PatternEntropy(90),
            &fixture.provider(true),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        PairingClientError::GovernanceProviderRejected
    ));
    tokio::time::timeout(Duration::from_secs(2), async {
        while delivery.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(delivery.load(Ordering::SeqCst), 1);
    assert!(!finished.load(Ordering::SeqCst));

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn post_install_confirmation_failure_is_not_reopened() {
    let fixture = Fixture::new();
    let finished = Arc::new(AtomicBool::new(false));
    let delivery = Arc::new(AtomicU8::new(0));
    let router = fixture
        .spawn_server(Arc::clone(&finished), Arc::clone(&delivery), true)
        .await;
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    assert!(
        PairingClient::new()
            .bootstrap(
                &client,
                router.endpoint().addr(),
                &fixture.transcript,
                &PairingSessionSecret::from_bytes(SESSION_SECRET),
                &fixture.bundle,
                fixture.approver.encryption_key(),
                &mut PatternEntropy(90),
                &fixture.provider(false),
            )
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(2), async {
        while delivery.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(finished.load(Ordering::SeqCst));
    assert_eq!(delivery.load(Ordering::SeqCst), 2);

    client.close().await;
    router.shutdown().await.unwrap();
}

struct Fixture {
    initiator_transport: SecretKey,
    approver_transport: SecretKey,
    approver: Arc<DeviceKeyBundle>,
    initiator: Arc<DeviceKeyBundle>,
    transcript: PairingPreAuthorizationTranscript,
    bundle: PairingBootstrapBundle,
    governance: Vec<GovernanceEnvelope>,
}

impl Fixture {
    fn new() -> Self {
        let initiator_transport = SecretKey::from_bytes(&[41; 32]);
        let approver_transport = SecretKey::from_bytes(&[42; 32]);
        let approver = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap());
        let initiator = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap());
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let approver_endpoint = IrohEndpointId::from_bytes(*approver_transport.public().as_bytes());
        let initiator_endpoint =
            IrohEndpointId::from_bytes(*initiator_transport.public().as_bytes());
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_manifest = manifest(
            &root,
            1,
            authorize_approver.unsigned.governance_op_id,
            vec![entry(&approver, approver_endpoint)],
        );
        let stale_proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(stale_manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorize_approver.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([33; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: initiator_endpoint,
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        };
        let proof_bytes =
            ManifestProofBytes::new(encode_canonical_body(&stale_proof).unwrap()).unwrap();
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &stale_proof.manifest.decode().unwrap(),
            stale_proof.governance_operations.as_slice(),
        )
        .unwrap();
        let binding = approver
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Pairing(offer.session_id),
                signer_device_id: approver.device_id(),
                signer_device_generation: approver.generation(),
                commitment,
            })
            .unwrap();
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: approver_endpoint,
                approver_device_id: approver.device_id(),
                approver_device_generation: approver.generation(),
                approver_manifest_id: stale_manifest.manifest_id,
                approver_encryption_public_key: approver.encryption_key().public_key(),
                approver_route: None,
                approver_nonce: PairingNonce::from_bytes([35; 32]),
                manifest_authority: ManifestAuthorityCarrier {
                    version: WireVersion::new(),
                    binding,
                    inline_manifest_proof: Some(proof_bytes),
                },

                ext: Default::default(),
            },
            offer,
        };
        let authorization = root
            .authorize_pending_device(
                &initiator,
                initiator_endpoint,
                GovernanceRefs::new(vec![authorize_approver.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let current_manifest = manifest(
            &root,
            2,
            authorization.unsigned.governance_op_id,
            vec![entry(&approver, approver_endpoint)],
        );
        let bundle = PairingBootstrapBundle {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id: transcript.offer.session_id,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization.unsigned.governance_op_id,
            authorization_operation: authorization.clone(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(current_manifest))
                .expect("canonical manifest fixture"),
            source_device_id: approver.device_id(),
            source_device_generation: approver.generation(),
            source_endpoint_id: approver_endpoint,
            source_route: None,
            account_route: None,
            catch_up: PairingBootstrapCatchUpPlan {
                governance_heads: GovernanceRefs::new(vec![
                    authorization.unsigned.governance_op_id,
                ])
                .unwrap(),
                governance_page_records: 512,
                document_catalog_page_records: 256,
                require_complete_governance: true,
                require_complete_document_catalog: true,
            },
            document_hints: PairingBootstrapDocuments::new(Vec::new()).unwrap(),
        };
        Self {
            initiator_transport,
            approver_transport,
            approver,
            initiator,
            transcript,
            bundle,
            governance: vec![authorize_approver, authorization],
        }
    }

    async fn spawn_server(
        &self,
        finished: Arc<AtomicBool>,
        delivery: Arc<AtomicU8>,
        tamper_confirmation: bool,
    ) -> iroh::protocol::Router {
        let server = EndpointConfig::new(self.initiator_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        HubRouterBuilder::new(server)
            .accept_handler(
                HubProtocol::Pairing,
                PairingHandler::new(BootstrapService {
                    initiator: Arc::clone(&self.initiator),
                    transcript: self.transcript.clone(),
                    entropy: Mutex::new(PatternEntropy(100)),
                    finished,
                    delivery,
                    tamper_confirmation,
                }),
            )
            .unwrap()
            .spawn()
            .unwrap()
    }

    fn provider(&self, reject: bool) -> GovernanceProvider {
        GovernanceProvider {
            approver: Arc::clone(&self.approver),
            manifest: self.bundle.manifest.decode().unwrap(),
            governance: self.governance.clone(),
            reject,
        }
    }
}

fn entry(device: &DeviceKeyBundle, endpoint_id: IrohEndpointId) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        iroh_endpoint_id: endpoint_id,
    }
}

fn manifest(
    root: &RootSigningKey,

    generation: u32,
    head: GovernanceOpId,
    mut entries: Vec<ActiveDeviceEntry>,
) -> DeviceManifest {
    entries.sort_by_key(|value| value.device_id);
    let id_body = ManifestIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation,
        governance_heads: GovernanceRefs::new(vec![head]).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
