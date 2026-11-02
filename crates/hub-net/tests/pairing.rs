use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
};

use hub_core::{
    account_governance::{AccountGovernancePage, AccountGovernanceRequest},
    bounded::{BoundedString, BoundedVec},
    governance::GovernanceRefs,
    ids::{IrohEndpointId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        derive_manifest_id,
    },
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthorityPage, ManifestAuthorityPageEnvelopes, ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingAuthorizationProposal, PairingAuthorizationRequest,
        PairingDirectAddresses, PairingPreAuthorizationTranscript, PairingRelayUrls,
        PairingSessionOffer, PairingSessionSecret,
    },
    pairing_bootstrap::{PairingBootstrapConfirmation, PairingBootstrapEnvelope},
    pairing_recovery::{PairingRecoveryInstalled, PairingRecoveryRequest},
    wire::{
        Ed25519Signature, PairingConfirmationCiphertext, PairingConfirmationRole, PairingMode,
        PairingNonce, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    PairingRecoveryExporterSecret, create_pairing_authorization_proposal,
    open_pairing_confirmation, seal_pairing_confirmation,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
    PairingBootstrapDelivery, PairingBootstrapService, PairingClient, PairingClientError,
    PairingHandler, PairingRecoveryService, PairingRecoveryServiceError, PairingResponseDelivery,
    PairingService, PairingServiceError, PreparedPairingBootstrap, PreparedPairingRecovery,
    PreparedPairingResponse,
};
use iroh::SecretKey;
use tokio::sync::Mutex;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct ConfirmService {
    initiator: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
    session_secret: PairingSessionSecret,
    entropy: Mutex<PatternEntropy>,
    authority_pages: Vec<ManifestAuthorityPage>,
    tamper_response: bool,
    delivery: Option<Arc<AtomicU8>>,
    /// The approvers that refused for the device limit, as the handler reported them.
    device_limit_refusals: Arc<std::sync::Mutex<Vec<AuthenticatedTransportPeer>>>,
}

impl fmt::Debug for ConfirmService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ConfirmService")
            .field("tamper_response", &self.tamper_response)
            .finish_non_exhaustive()
    }
}

impl PairingService for ConfirmService {
    type Pending = ();
    type PreAuthorizationAdmission = ();

    async fn admit_pre_authorization(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self::PreAuthorizationAdmission, PairingServiceError> {
        if peer.endpoint_id() != transcript.challenge.approver_endpoint_id
            || transcript != &self.transcript
        {
            return Err(PairingServiceError::Rejected);
        }
        Ok(())
    }

    fn abort_pre_authorization(&self, (): Self::PreAuthorizationAdmission) {}

    async fn prepare(
        &self,
        (): Self::PreAuthorizationAdmission,
        _peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        authority_pages: Vec<ManifestAuthorityPage>,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: hub_core::pairing::PairingConfirmation,
    ) -> Result<PreparedPairingResponse<Self::Pending>, PairingServiceError> {
        if authority_pages != self.authority_pages {
            return Err(PairingServiceError::Rejected);
        }
        open_pairing_confirmation(
            self.initiator.encryption_key(),
            &self.session_secret,
            &exporter_secret,
            &transcript,
            PairingConfirmationRole::APPROVER,
            &approver_confirmation,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        let mut entropy = self.entropy.lock().await;
        let mut response = seal_pairing_confirmation(
            &self.session_secret,
            &exporter_secret,
            &transcript,
            PairingConfirmationRole::INITIATOR,
            &mut *entropy,
        )
        .map_err(|_| PairingServiceError::Rejected)?;
        if self.tamper_response {
            let mut ciphertext = *response.ciphertext.as_bytes();
            ciphertext[0] ^= 1;
            response.ciphertext = PairingConfirmationCiphertext::from_bytes(ciphertext);
        }
        Ok(PreparedPairingResponse::new(response, ()))
    }

    fn finalize(
        &self,
        (): Self::Pending,
        delivery: PairingResponseDelivery,
    ) -> Result<(), PairingServiceError> {
        if let Some(observed) = &self.delivery {
            observed.store(
                match delivery {
                    PairingResponseDelivery::Acknowledged => 1,
                    PairingResponseDelivery::Failed => 2,
                },
                Ordering::SeqCst,
            );
        }
        Ok(())
    }

    async fn authorization_proposal(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PairingAuthorizationRequest,
    ) -> Result<PairingAuthorizationProposal, PairingServiceError> {
        if peer.endpoint_id() != self.transcript.challenge.approver_endpoint_id
            || request.validate_for_transcript(&self.transcript).is_err()
        {
            return Err(PairingServiceError::Rejected);
        }
        let mut proposal =
            create_pairing_authorization_proposal(&self.initiator, &self.transcript, None)
                .map_err(|_| PairingServiceError::Rejected)?;
        if self.tamper_response {
            let mut signature = *proposal.stable_device_proof.device_signature.as_bytes();
            signature[0] ^= 1;
            proposal.stable_device_proof.device_signature = Ed25519Signature::from_bytes(signature);
        }
        Ok(proposal)
    }

    fn device_limit_reached(&self, peer: AuthenticatedTransportPeer) {
        self.device_limit_refusals.lock().unwrap().push(peer);
    }
}

impl PairingBootstrapService for ConfirmService {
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
        _exporter_secret: PairingExporterSecret,
        _envelope: PairingBootstrapEnvelope,
    ) -> Result<PreparedPairingBootstrap<Self::BootstrapPending>, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn verify_bootstrap_pages(
        &self,
        _pending: &mut Self::BootstrapPending,
        _pages: Vec<AccountGovernancePage>,
    ) -> Result<(), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn install_bootstrap(
        &self,
        _pending: &mut Self::BootstrapPending,
    ) -> Result<(), PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    async fn prepare_bootstrap_confirmation(
        &self,
        _pending: &mut Self::BootstrapPending,
    ) -> Result<PairingBootstrapConfirmation, PairingServiceError> {
        Err(PairingServiceError::Rejected)
    }

    fn finalize_bootstrap(
        &self,
        _pending: Self::BootstrapPending,
        _delivery: PairingBootstrapDelivery,
    ) {
    }
}

#[derive(Debug)]
struct RejectRecoveryService;

impl PairingRecoveryService for RejectRecoveryService {
    type Pending = ();

    async fn prepare(
        &self,
        _peer: AuthenticatedTransportPeer,
        _request: PairingRecoveryRequest,
        _exporter: PairingRecoveryExporterSecret,
    ) -> Result<PreparedPairingRecovery<Self::Pending>, PairingRecoveryServiceError> {
        Err(PairingRecoveryServiceError::Unavailable)
    }

    async fn governance_pages(
        &self,
        _pending: &mut Self::Pending,
        _request: AccountGovernanceRequest,
    ) -> Result<Vec<AccountGovernancePage>, PairingRecoveryServiceError> {
        Err(PairingRecoveryServiceError::Unavailable)
    }

    fn finalize(
        &self,
        _pending: Self::Pending,
        _installed: PairingRecoveryInstalled,
    ) -> Result<(), PairingRecoveryServiceError> {
        Err(PairingRecoveryServiceError::Unavailable)
    }
}

#[tokio::test]
async fn pairing_confirmation_is_bound_to_authenticated_iroh_connection() {
    let fixture = Fixture::new();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let handler = PairingHandler::new(fixture.service(false))
        .with_recovery(server.id(), RejectRecoveryService);
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, handler)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    PairingClient::new()
        .confirm_with_authority_pages(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.authority_pages,
            &PairingSessionSecret::from_bytes(Fixture::SESSION_SECRET),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(70),
        )
        .await
        .unwrap();

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn device_limit_close_reaches_the_joiner_as_its_own_error() {
    let fixture = Fixture::new();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let service = fixture.service(false);
    let refusals = Arc::clone(&service.device_limit_refusals);
    let handler = PairingHandler::new(service).with_recovery(server.id(), RejectRecoveryService);
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, handler)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    PairingClient::new()
        .refuse_for_device_limit(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    let reported = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(peer) = refusals.lock().unwrap().first().copied() {
                break peer;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the joiner hears the device-limit refusal");
    assert_eq!(reported.endpoint_id().as_bytes(), client.id().as_bytes());

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn pairing_client_rejects_wrong_transcript_endpoint_before_dial() {
    let fixture = Fixture::new();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let wrong_destination = iroh::EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public());

    let error = PairingClient::new()
        .confirm_with_authority_pages(
            &client,
            wrong_destination,
            &fixture.transcript,
            &fixture.authority_pages,
            &PairingSessionSecret::from_bytes(Fixture::SESSION_SECRET),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(71),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, PairingClientError::EndpointMismatch));

    client.close().await;
}

#[tokio::test]
async fn pairing_client_rejects_tampered_initiator_confirmation() {
    let fixture = Fixture::new();
    let delivery = Arc::new(AtomicU8::new(0));
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::Pairing,
            PairingHandler::new(fixture.service_with_delivery(true, Arc::clone(&delivery))),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = PairingClient::new()
        .confirm_with_authority_pages(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.authority_pages,
            &PairingSessionSecret::from_bytes(Fixture::SESSION_SECRET),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(72),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, PairingClientError::Crypto(_)));
    for _ in 0..50 {
        if delivery.load(Ordering::SeqCst) == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    assert_eq!(delivery.load(Ordering::SeqCst), 2);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn pairing_reconnect_returns_verified_authorization_proposal() {
    let fixture = Fixture::new();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::Pairing,
            PairingHandler::new(fixture.service(false)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let verified = PairingClient::new()
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    assert_eq!(
        verified.proposal().session_id,
        fixture.transcript.offer.session_id
    );
    assert_eq!(
        verified
            .proposal()
            .stable_device_proof
            .unsigned
            .iroh_endpoint_id,
        fixture.transcript.offer.initiator_endpoint_id
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn pairing_reconnect_rejects_tampered_device_signature() {
    let fixture = Fixture::new();
    let server = EndpointConfig::new(fixture.initiator_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::Pairing,
            PairingHandler::new(fixture.service(true)),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();

    let error = PairingClient::new()
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap_err();
    assert!(matches!(error, PairingClientError::Crypto(_)));

    client.close().await;
    router.shutdown().await.unwrap();
}

struct Fixture {
    initiator_transport: SecretKey,
    approver_transport: SecretKey,
    approver: DeviceKeyBundle,
    transcript: PairingPreAuthorizationTranscript,
    authority_pages: Vec<ManifestAuthorityPage>,
}

impl Fixture {
    const SESSION_SECRET: [u8; 32] = [60; 32];

    fn new() -> Self {
        let initiator_transport = SecretKey::from_bytes(&[41; 32]);
        let approver_transport = SecretKey::from_bytes(&[42; 32]);
        let initiator = DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap();
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let account_id = root.account_id();
        let approver_endpoint_id =
            IrohEndpointId::from_bytes(*approver_transport.public().as_bytes());
        let authorize_approver = root
            .authorize_device(
                &approver,
                approver_endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let id_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(vec![authorize_approver.unsigned.governance_op_id])
                .unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_public_key: approver.signing_key().public_key(),
                encryption_public_key: approver.encryption_key().public_key(),
                iroh_endpoint_id: approver_endpoint_id,
            }])
            .unwrap(),
        };
        let manifest_id = derive_manifest_id(&id_body).unwrap();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(
                &(DeviceManifest {
                    version: WireVersion::new(),
                    manifest_id,
                    id_body,
                }),
            )
            .expect("canonical manifest fixture"),
            governance_operations: BoundedVec::new(vec![authorize_approver]).unwrap(),
            checkpoint: None,
        };
        let session_id = PairingSessionId::from_bytes([40; 16]);
        let offer = PairingSessionOffer {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            expires_at_ms: 300_000,
            initiator_endpoint_id: IrohEndpointId::from_bytes(
                *initiator_transport.public().as_bytes(),
            ),
            initiator_device_id: initiator.device_id(),
            proposed_device_generation: initiator.generation(),
            signing_public_key: initiator.signing_key().public_key(),
            encryption_public_key: initiator.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".into()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(vec![
                BoundedString::<RELAY_URL_BYTES>::new("https://relay.example/".into()).unwrap(),
            ])
            .unwrap(),
            initiator_nonce: PairingNonce::from_bytes([43; 32]),
        };
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &proof.manifest.decode().unwrap(),
            proof.governance_operations.as_slice(),
        )
        .unwrap();
        let binding = approver
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Pairing(session_id),
                signer_device_id: approver.device_id(),
                signer_device_generation: approver.generation(),
                commitment: commitment.clone(),
            })
            .unwrap();
        let authority_pages = vec![ManifestAuthorityPage {
            ext: Default::default(),
            version: WireVersion::new(),
            binding_id: binding.binding_id,
            commitment,
            page_index: 0,
            envelopes: ManifestAuthorityPageEnvelopes::new(
                proof.governance_operations.clone().into_inner(),
            )
            .unwrap(),
            next_cursor: None,
            complete: true,
        }];
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: account_id,
            approver_endpoint_id,
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: manifest_id,
            approver_encryption_public_key: approver.encryption_key().public_key(),
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([44; 32]),
            manifest_authority: ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: None,
            },

            ext: Default::default(),
        };
        Self {
            initiator_transport,
            approver_transport,
            approver,
            transcript: PairingPreAuthorizationTranscript {
                version: WireVersion::new(),
                offer,
                challenge,
            },
            authority_pages,
        }
    }

    fn service(&self, tamper_response: bool) -> ConfirmService {
        ConfirmService {
            initiator: DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap(),
            transcript: self.transcript.clone(),
            session_secret: PairingSessionSecret::from_bytes(Self::SESSION_SECRET),
            entropy: Mutex::new(PatternEntropy(80)),
            authority_pages: self.authority_pages.clone(),
            tamper_response,
            delivery: None,
            device_limit_refusals: Arc::default(),
        }
    }

    fn service_with_delivery(
        &self,
        tamper_response: bool,
        delivery: Arc<AtomicU8>,
    ) -> ConfirmService {
        let mut service = self.service(tamper_response);
        service.delivery = Some(delivery);
        service
    }
}
