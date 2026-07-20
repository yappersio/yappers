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
    codec::encode_canonical_body,
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, RELAY_URL_BYTES},
    manifest::{
        ActiveDeviceEntry, DeviceManifest, ManifestGovernanceProof, ManifestIdBody,
        ManifestProofBytes, TransportBinding, TransportBindingUnsigned, derive_manifest_id,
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
    DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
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
    tamper_response: bool,
    delivery: Option<Arc<AtomicU8>>,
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

    async fn prepare(
        &self,
        _peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: hub_core::pairing::PairingConfirmation,
    ) -> Result<PreparedPairingResponse<Self::Pending>, PairingServiceError> {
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
            create_pairing_authorization_proposal(&self.initiator, &self.transcript, 1)
                .map_err(|_| PairingServiceError::Rejected)?;
        if self.tamper_response {
            let mut signature = *proposal
                .initial_transport_binding
                .device_signature
                .as_bytes();
            signature[0] ^= 1;
            proposal.initial_transport_binding.device_signature =
                Ed25519Signature::from_bytes(signature);
        }
        Ok(proposal)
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

    fn install_bootstrap(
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
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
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
async fn pairing_client_rejects_wrong_transcript_endpoint_before_dial() {
    let fixture = Fixture::new();
    let client = EndpointConfig::new(fixture.approver_transport.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let wrong_destination = iroh::EndpointAddr::new(SecretKey::from_bytes(&[99; 32]).public());

    let error = PairingClient::new()
        .confirm(
            &client,
            wrong_destination,
            &fixture.transcript,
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
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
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
            .initial_transport_binding
            .unsigned
            .addressing_generation,
        1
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
}

impl Fixture {
    const SESSION_SECRET: [u8; 32] = [60; 32];

    fn new() -> Self {
        let initiator_transport = SecretKey::from_bytes(&[41; 32]);
        let approver_transport = SecretKey::from_bytes(&[42; 32]);
        let initiator = DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap();
        let approver = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let account_id = AccountId::from_bytes([30; 32]);
        let approver_endpoint_id =
            IrohEndpointId::from_bytes(*approver_transport.public().as_bytes());
        let transport_binding = TransportBinding {
            version: WireVersion::new(),
            unsigned: TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id,
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                iroh_endpoint_id: approver_endpoint_id,
                addressing_generation: 1,
                direct_addresses: BoundedVec::new(Vec::new()).unwrap(),
                relay_urls: BoundedVec::new(Vec::new()).unwrap(),
            },
            device_signature: Ed25519Signature::from_bytes([32; 64]),
        };
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: BoundedVec::new(Vec::new()).unwrap(),
            active_devices: BoundedVec::new(vec![ActiveDeviceEntry {
                device_id: approver.device_id(),
                device_generation: approver.generation(),
                signing_public_key: approver.signing_key().public_key(),
                encryption_public_key: approver.encryption_key().public_key(),
                transport_binding,
            }])
            .unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([33; 32]),
        };
        let manifest_id = derive_manifest_id(&id_body).unwrap();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: DeviceManifest {
                version: WireVersion::new(),
                manifest_id,
                id_body,
            },
            governance_operations: BoundedVec::new(Vec::new()).unwrap(),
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
            approver_nonce: PairingNonce::from_bytes([44; 32]),
            manifest_governance_proof: ManifestProofBytes::new(
                encode_canonical_body(&proof).unwrap(),
            )
            .unwrap(),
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
        }
    }

    fn service(&self, tamper_response: bool) -> ConfirmService {
        ConfirmService {
            initiator: DeviceKeyBundle::generate(2, &mut PatternEntropy(10)).unwrap(),
            transcript: self.transcript.clone(),
            session_secret: PairingSessionSecret::from_bytes(Self::SESSION_SECRET),
            entropy: Mutex::new(PatternEntropy(80)),
            tamper_response,
            delivery: None,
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
