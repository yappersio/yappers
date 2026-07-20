use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody, AccountGovernancePage,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned, AccountGovernanceRequest,
        derive_account_governance_closure_id,
    },
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{GovernanceOpId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::DIRECT_ADDRESS_STRING_BYTES,
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses,
        GovernanceProofOperations, ManifestGovernanceProof, ManifestIdBody, ManifestProofBytes,
        RelayUrls, TransportBinding, TransportBindingUnsigned, derive_manifest_id,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingAuthorizationRequest,
        PairingDirectAddresses, PairingPreAuthorizationTranscript, PairingRelayUrls,
        PairingSessionOffer, PairingSessionSecret, derive_pairing_transcript_digest,
    },
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapCatchUpPlan, PairingBootstrapConfirmation,
        PairingBootstrapDocuments, PairingBootstrapEnvelope,
    },
    pairing_recovery::{PairingRecoveryDeviceSelector, PairingRecoveryInstalled},
    wire::{PairingConfirmationRole, PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    PairingRecoveryExporterSecret, RootSigningKey, create_pairing_authorization_proposal,
    open_pairing_confirmation, prepare_pairing_recovery_request, seal_pairing_confirmation,
    seal_pairing_recovery_bootstrap, verify_pairing_recovery_request,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    PairingBootstrapDelivery, PairingBootstrapService, PairingClient, PairingHandler,
    PairingRecoveryClient, PairingRecoveryClientError, PairingRecoveryService,
    PairingRecoveryServiceError, PairingResponseDelivery, PairingService, PairingServiceError,
    PreparedPairingBootstrap, PreparedPairingRecovery, PreparedPairingResponse,
};
use iroh::SecretKey;
use tokio::sync::Mutex;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const QR_SESSION_SECRET: [u8; 32] = [0x70; 32];

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum RecoveryBehavior {
    Normal,
    WrongExporter,
    WrongSource,
    TamperedBootstrap,
    MismatchedBundle,
    TooManyPages,
}

struct RecoveryService {
    source: Arc<DeviceKeyBundle>,
    source_selector: PairingRecoveryDeviceSelector,
    source_endpoint_id: IrohEndpointId,
    bundle: PairingBootstrapBundle,
    governance: Vec<RootGovernanceEnvelope>,
    entropy: Mutex<PatternEntropy>,
    finalized: Arc<AtomicBool>,
    behavior: RecoveryBehavior,
}

impl fmt::Debug for RecoveryService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecoveryService")
            .field("behavior", &self.behavior)
            .finish_non_exhaustive()
    }
}

impl PairingRecoveryService for RecoveryService {
    type Pending = ();

    async fn prepare(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: hub_core::pairing_recovery::PairingRecoveryRequest,
        exporter: PairingRecoveryExporterSecret,
    ) -> Result<PreparedPairingRecovery<Self::Pending>, PairingRecoveryServiceError> {
        let raw_wrong_exporter = PairingRecoveryExporterSecret::try_from_bytes([0x77; 32])
            .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
        let exporter = if matches!(self.behavior, RecoveryBehavior::WrongExporter) {
            &raw_wrong_exporter
        } else {
            &exporter
        };
        let expected_source = if matches!(self.behavior, RecoveryBehavior::WrongSource) {
            PairingRecoveryDeviceSelector {
                device_id: request.unsigned.requester.device_id,
                ..self.source_selector
            }
        } else {
            self.source_selector
        };
        let verified = verify_pairing_recovery_request(
            &request,
            expected_source,
            self.source_endpoint_id,
            exporter,
        )
        .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
        let mut entropy = self.entropy.lock().await;
        let mut bootstrap = seal_pairing_recovery_bootstrap(
            &self.source,
            &verified,
            &self.bundle,
            exporter,
            &mut *entropy,
        )
        .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
        if matches!(self.behavior, RecoveryBehavior::TamperedBootstrap) {
            let mut ciphertext = bootstrap.unsigned.ciphertext.as_slice().to_vec();
            ciphertext[0] ^= 0x80;
            bootstrap.unsigned.ciphertext =
                hub_core::pairing_recovery::PairingRecoveryCiphertext::new(ciphertext)
                    .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
        }
        let mut returned_bundle = self.bundle.clone();
        if matches!(self.behavior, RecoveryBehavior::MismatchedBundle) {
            returned_bundle.catch_up.governance_page_records = 511;
        }
        Ok(PreparedPairingRecovery::new(bootstrap, returned_bundle, ()))
    }

    async fn governance_pages(
        &self,
        (): &mut Self::Pending,
        request: AccountGovernanceRequest,
    ) -> Result<Vec<AccountGovernancePage>, PairingRecoveryServiceError> {
        let page = governance_page(&self.source, &self.bundle, &self.governance, &request)?;
        if matches!(self.behavior, RecoveryBehavior::TooManyPages) {
            Ok(vec![page; 257])
        } else {
            Ok(vec![page])
        }
    }

    fn finalize(
        &self,
        (): Self::Pending,
        _installed: PairingRecoveryInstalled,
    ) -> Result<(), PairingRecoveryServiceError> {
        self.finalized.store(true, Ordering::SeqCst);
        Ok(())
    }
}

struct QrPairingService {
    initiator: Arc<DeviceKeyBundle>,
    transcript: PairingPreAuthorizationTranscript,
    entropy: Mutex<PatternEntropy>,
}

impl fmt::Debug for QrPairingService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QrPairingService")
            .finish_non_exhaustive()
    }
}

impl PairingService for QrPairingService {
    type Pending = ();

    async fn prepare(
        &self,
        _peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter: PairingExporterSecret,
        confirmation: hub_core::pairing::PairingConfirmation,
    ) -> Result<PreparedPairingResponse<Self::Pending>, PairingServiceError> {
        if transcript != self.transcript {
            return Err(PairingServiceError::Rejected);
        }
        let secret = PairingSessionSecret::from_bytes(QR_SESSION_SECRET);
        open_pairing_confirmation(
            self.initiator.encryption_key(),
            &secret,
            &exporter,
            &transcript,
            PairingConfirmationRole::APPROVER,
            &confirmation,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        let mut entropy = self.entropy.lock().await;
        let response = seal_pairing_confirmation(
            &secret,
            &exporter,
            &transcript,
            PairingConfirmationRole::INITIATOR,
            &mut *entropy,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        Ok(PreparedPairingResponse::new(response, ()))
    }

    fn finalize(
        &self,
        (): Self::Pending,
        _delivery: PairingResponseDelivery,
    ) -> Result<(), PairingServiceError> {
        Ok(())
    }

    async fn authorization_proposal(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: PairingAuthorizationRequest,
    ) -> Result<PairingAuthorizationProposal, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }
}

impl PairingBootstrapService for QrPairingService {
    type BootstrapPending = ();

    async fn bootstrap_transcript(
        &self,
        _peer: AuthenticatedTransportPeer,
        _session_id: PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn prepare_bootstrap(
        &self,
        _peer: AuthenticatedTransportPeer,
        _transcript: PairingPreAuthorizationTranscript,
        _exporter: PairingExporterSecret,
        _envelope: PairingBootstrapEnvelope,
    ) -> Result<PreparedPairingBootstrap<Self::BootstrapPending>, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn verify_bootstrap_pages(
        &self,
        (): &mut Self::BootstrapPending,
        _pages: Vec<AccountGovernancePage>,
    ) -> Result<(), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn install_bootstrap(
        &self,
        (): &mut Self::BootstrapPending,
    ) -> Result<(), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn prepare_bootstrap_confirmation(
        &self,
        (): &mut Self::BootstrapPending,
    ) -> Result<PairingBootstrapConfirmation, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn finalize_bootstrap(&self, (): Self::BootstrapPending, _delivery: PairingBootstrapDelivery) {}
}

#[tokio::test]
async fn combined_handler_serves_qr_and_recovery_on_one_router() {
    let fixture = Fixture::new();
    let finalized = Arc::new(AtomicBool::new(false));
    let (router, client_endpoint) = fixture
        .spawn(RecoveryBehavior::Normal, Arc::clone(&finalized))
        .await;

    PairingClient::new()
        .confirm(
            &client_endpoint,
            router.endpoint().addr(),
            &fixture.qr_transcript,
            &PairingSessionSecret::from_bytes(QR_SESSION_SECRET),
            fixture.requester.encryption_key(),
            &mut PatternEntropy(70),
        )
        .await
        .unwrap();

    let session = fixture
        .begin(&client_endpoint, router.endpoint().addr(), 80)
        .await
        .unwrap();
    assert_eq!(session.opened().bundle(), &fixture.bundle);
    assert_eq!(session.governance_pages().len(), 1);
    assert!(!finalized.load(Ordering::SeqCst));

    session.acknowledge(&fixture.requester).await.unwrap();
    assert!(finalized.load(Ordering::SeqCst));
    client_endpoint.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn dropping_pending_install_session_sends_no_ack() {
    let fixture = Fixture::new();
    let finalized = Arc::new(AtomicBool::new(false));
    let (router, client_endpoint) = fixture
        .spawn(RecoveryBehavior::Normal, Arc::clone(&finalized))
        .await;
    let session = fixture
        .begin(&client_endpoint, router.endpoint().addr(), 81)
        .await
        .unwrap();
    drop(session);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!finalized.load(Ordering::SeqCst));
    client_endpoint.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn endpoint_mismatch_fails_before_connect() {
    let fixture = Fixture::new();
    let finalized = Arc::new(AtomicBool::new(false));
    let (router, _client_endpoint) = fixture
        .spawn(RecoveryBehavior::Normal, Arc::clone(&finalized))
        .await;
    let wrong_endpoint =
        EndpointConfig::new(SecretKey::from_bytes(&[0x61; 32]), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
    let error = fixture
        .begin(&wrong_endpoint, router.endpoint().addr(), 82)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        PairingRecoveryClientError::EndpointMismatch
    ));
    assert!(!finalized.load(Ordering::SeqCst));
    wrong_endpoint.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn wrong_exporter_source_tamper_and_page_cap_fail_closed() {
    for (index, behavior) in [
        RecoveryBehavior::WrongExporter,
        RecoveryBehavior::WrongSource,
        RecoveryBehavior::TamperedBootstrap,
        RecoveryBehavior::MismatchedBundle,
        RecoveryBehavior::TooManyPages,
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new();
        let finalized = Arc::new(AtomicBool::new(false));
        let (router, client_endpoint) = fixture.spawn(behavior, Arc::clone(&finalized)).await;
        let result = fixture
            .begin(
                &client_endpoint,
                router.endpoint().addr(),
                90 + u8::try_from(index).unwrap(),
            )
            .await;
        assert!(result.is_err(), "behavior {behavior:?} unexpectedly passed");
        assert!(!finalized.load(Ordering::SeqCst));
        client_endpoint.close().await;
        router.shutdown().await.unwrap();
    }
}

struct Fixture {
    source_transport: SecretKey,
    requester_transport: SecretKey,
    source: Arc<DeviceKeyBundle>,
    requester: Arc<DeviceKeyBundle>,
    qr_transcript: PairingPreAuthorizationTranscript,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    source_selector: PairingRecoveryDeviceSelector,
    source_endpoint_id: IrohEndpointId,
    bundle: PairingBootstrapBundle,
    governance: Vec<RootGovernanceEnvelope>,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mailbox = MailboxInboxId::from_bytes([30; 32]);
        let source = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap());
        let requester = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap());
        let source_transport = SecretKey::from_bytes(&[31; 32]);
        let requester_transport = SecretKey::from_bytes(&[32; 32]);
        let source_endpoint_id = endpoint_id(&source_transport);
        let requester_endpoint_id = endpoint_id(&requester_transport);
        let source_binding = binding(&root, &source, source_endpoint_id);
        let authorize_source = root
            .authorize_device(
                &source,
                source_binding.clone(),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let stale_manifest = manifest(
            &root,
            mailbox,
            1,
            vec![authorize_source.unsigned.governance_op_id],
            vec![entry(&source, source_binding.clone())],
        );
        let stale_proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: stale_manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorize_source.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([33; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: requester_endpoint_id,
            initiator_device_id: requester.device_id(),
            proposed_device_generation: requester.generation(),
            signing_public_key: requester.signing_key().public_key(),
            encryption_public_key: requester.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([34; 32]),
        };
        let transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: source_endpoint_id,
                approver_device_id: source.device_id(),
                approver_device_generation: source.generation(),
                approver_manifest_id: stale_manifest.manifest_id,
                approver_encryption_public_key: source.encryption_key().public_key(),
                approver_nonce: PairingNonce::from_bytes([35; 32]),
                manifest_governance_proof: ManifestProofBytes::new(
                    encode_canonical_body(&stale_proof).unwrap(),
                )
                .unwrap(),
            },
            offer,
        };
        let proposal = create_pairing_authorization_proposal(&requester, &transcript, 1).unwrap();
        let authorization = root
            .authorize_device(
                &requester,
                proposal.initial_transport_binding.clone(),
                mailbox,
                GovernanceRefs::new(vec![authorize_source.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let current_manifest = manifest(
            &root,
            mailbox,
            2,
            vec![authorization.unsigned.governance_op_id],
            vec![
                entry(&source, source_binding.clone()),
                entry(&requester, proposal.initial_transport_binding.clone()),
            ],
        );
        let qr_approver_binding = binding(&root, &requester, requester_endpoint_id);
        let authorize_qr_approver = root
            .authorize_device(
                &requester,
                qr_approver_binding.clone(),
                mailbox,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let qr_manifest = manifest(
            &root,
            mailbox,
            1,
            vec![authorize_qr_approver.unsigned.governance_op_id],
            vec![entry(&requester, qr_approver_binding)],
        );
        let qr_proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: qr_manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorize_qr_approver])
                .unwrap(),
            checkpoint: None,
        };
        let qr_offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id: PairingSessionId::from_bytes([0x51; 16]),
            expires_at_ms: 300_000,
            initiator_endpoint_id: source_endpoint_id,
            initiator_device_id: source.device_id(),
            proposed_device_generation: source.generation(),
            signing_public_key: source.signing_key().public_key(),
            encryption_public_key: source.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:5050".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([0x52; 32]),
        };
        let qr_transcript = PairingPreAuthorizationTranscript {
            version: WireVersion::new(),
            challenge: PairingApproverChallenge {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: qr_offer.session_id,
                requested_account_id: root.account_id(),
                approver_endpoint_id: requester_endpoint_id,
                approver_device_id: requester.device_id(),
                approver_device_generation: requester.generation(),
                approver_manifest_id: qr_manifest.manifest_id,
                approver_encryption_public_key: requester.encryption_key().public_key(),
                approver_nonce: PairingNonce::from_bytes([0x53; 32]),
                manifest_governance_proof: ManifestProofBytes::new(
                    encode_canonical_body(&qr_proof).unwrap(),
                )
                .unwrap(),
            },
            offer: qr_offer,
        };
        let bundle = PairingBootstrapBundle {
            version: WireVersion::new(),
            session_id: proposal.session_id,
            transcript_digest: derive_pairing_transcript_digest(&transcript).unwrap(),
            authorization_operation_id: authorization.unsigned.governance_op_id,
            authorization_operation: authorization.clone(),
            source_transport_binding: source_binding,
            manifest: current_manifest,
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
        let source_selector = PairingRecoveryDeviceSelector {
            account_id: root.account_id(),
            device_id: source.device_id(),
            device_generation: source.generation(),
        };
        Self {
            source_transport,
            requester_transport,
            source,
            requester,
            qr_transcript,
            transcript,
            proposal,
            source_selector,
            source_endpoint_id,
            bundle,
            governance: vec![authorize_source, authorization],
        }
    }

    async fn spawn(
        &self,
        behavior: RecoveryBehavior,
        finalized: Arc<AtomicBool>,
    ) -> (iroh::protocol::Router, hub_net::IrohEndpoint) {
        let server = EndpointConfig::new(self.source_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        let handler = PairingHandler::new(QrPairingService {
            initiator: Arc::clone(&self.source),
            transcript: self.qr_transcript.clone(),
            entropy: Mutex::new(PatternEntropy(60)),
        })
        .with_recovery(
            server.id(),
            RecoveryService {
                source: Arc::clone(&self.source),
                source_selector: self.source_selector,
                source_endpoint_id: self.source_endpoint_id,
                bundle: self.bundle.clone(),
                governance: self.governance.clone(),
                entropy: Mutex::new(PatternEntropy(100)),
                finalized,
                behavior,
            },
        );
        let router = HubRouterBuilder::new(server)
            .accept_handler(HubProtocol::Pairing, handler)
            .unwrap()
            .spawn()
            .unwrap();
        let client = EndpointConfig::new(self.requester_transport.clone(), EndpointMode::LocalOnly)
            .bind()
            .await
            .unwrap();
        (router, client)
    }

    async fn begin(
        &self,
        endpoint: &hub_net::IrohEndpoint,
        destination: hub_net::IrohEndpointAddr,
        entropy: u8,
    ) -> Result<hub_net::PairingRecoveryInstallSession, PairingRecoveryClientError> {
        let prepared = prepare_pairing_recovery_request(
            &self.requester,
            &self.transcript,
            &self.proposal,
            self.source_selector,
            self.source_endpoint_id,
            &mut PatternEntropy(entropy),
        )
        .unwrap();
        PairingRecoveryClient::new()
            .begin(
                endpoint,
                destination,
                &self.requester,
                prepared,
                self.source.signing_key().public_key(),
                &mut PatternEntropy(entropy.wrapping_add(1)),
            )
            .await
    }
}

fn governance_page(
    source: &DeviceKeyBundle,
    bundle: &PairingBootstrapBundle,
    governance: &[RootGovernanceEnvelope],
    request: &AccountGovernanceRequest,
) -> Result<AccountGovernancePage, PairingRecoveryServiceError> {
    let mut governance = governance.to_vec();
    governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let evidence =
        AccountGovernanceEvidenceSetBody::from_envelopes(request.unsigned.account_id, &governance)
            .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
    let closure = AccountGovernanceClosureBody::from_evidence(
        request.unsigned.account_id,
        request.unsigned.target_manifest_id,
        request.unsigned.target_heads.clone(),
        request.unsigned.bootstrap_hash,
        &evidence,
    )
    .map_err(|_| PairingRecoveryServiceError::Unavailable)?;
    source
        .sign_account_governance_page(AccountGovernancePageUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: request.unsigned.account_id,
            target_manifest_id: request.unsigned.target_manifest_id,
            target_heads: request.unsigned.target_heads.clone(),
            bootstrap_hash: request.unsigned.bootstrap_hash,
            responder_device_id: source.device_id(),
            responder_device_generation: source.generation(),
            responder_manifest_id: bundle.manifest.manifest_id,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_account_governance_closure_id(&closure)
                .map_err(|_| PairingRecoveryServiceError::Unavailable)?,
            closure,
            page_index: 0,
            envelopes: AccountGovernancePageEnvelopes::new(governance)
                .map_err(|_| PairingRecoveryServiceError::Unavailable)?,
            next_cursor: None,
            complete: true,
        })
        .map_err(|_| PairingRecoveryServiceError::Unavailable)
}

fn endpoint_id(secret: &SecretKey) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

fn binding(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint: IrohEndpointId,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id: root.account_id(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: endpoint,
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

fn entry(device: &DeviceKeyBundle, transport_binding: TransportBinding) -> ActiveDeviceEntry {
    ActiveDeviceEntry {
        device_id: device.device_id(),
        device_generation: device.generation(),
        signing_public_key: device.signing_key().public_key(),
        encryption_public_key: device.encryption_key().public_key(),
        transport_binding,
    }
}

fn manifest(
    root: &RootSigningKey,
    mailbox: MailboxInboxId,
    generation: u32,
    mut heads: Vec<GovernanceOpId>,
    mut entries: Vec<ActiveDeviceEntry>,
) -> DeviceManifest {
    heads.sort();
    entries.sort_by_key(|entry| entry.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: root.account_id(),
        generation,
        governance_heads: GovernanceRefs::new(heads).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
        mailbox_inbox_id: mailbox,
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
