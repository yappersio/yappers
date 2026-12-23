use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    ids::{DeviceId, IrohEndpointId, PairingSessionId},
    limits::{DIRECT_ADDRESS_STRING_BYTES, PAIRING_SESSION_CONTROL_TTL_MS},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier, ManifestAuthorityCommitment,
        ManifestAuthoritySubject,
    },
    pairing::{
        PairingApproverChallenge, PairingDirectAddresses, PairingPreAuthorizationTranscript,
        PairingQrPayload, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
    },
    wire::{PairingConfirmationRole, PairingMode, PairingNonce, WireVersion},
};
#[cfg(windows)]
use hub_core::{
    limits::PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS,
    pairing::{PairingAuthorizationRequest, derive_pairing_transcript_digest},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, PairingExporterSecret,
    RootSigningKey, seal_pairing_confirmation, verify_pairing_authorization_proposal,
};
#[cfg(windows)]
use hub_crypto::{IrohEndpointSecret, VaultRecordKind};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohEndpoint, PairingClient, PairingHandler,
    PairingResponseDelivery, PairingService, PairingServiceError,
};
#[cfg(windows)]
use hub_store::{Store, VaultKey};
use hub_viewbase::validate_complete_governance;
use iroh::{SecretKey, protocol::Router};

use super::{
    MAX_AUTHENTICATED_HANDOFFS, PairingClock, PairingConfirmationService,
    PairingConfirmationServiceError, PairingNow, ReservedClaimGuard,
};
use crate::PairingSessionRegistryError;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

pub(crate) struct PatternEntropy(pub(crate) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FixedClock(Arc<Mutex<PairingNow>>);

impl FixedClock {
    pub(crate) fn new(now: PairingNow) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }

    pub(crate) fn set(&self, now: PairingNow) {
        *self.0.lock().unwrap() = now;
    }
}

impl PairingClock for FixedClock {
    fn now(&self) -> PairingNow {
        *self.0.lock().unwrap()
    }
}

#[tokio::test]
async fn acknowledged_iroh_exchange_yields_one_authenticated_handoff() {
    let fixture = Fixture::new();
    let (service, clock) = fixture.service_with_clock();
    clock.set(PairingNow::new(1, 0));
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

    PairingClient::new()
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(70),
        )
        .await
        .unwrap();

    let authenticated = take_eventually(&service, fixture.session_id()).await;
    assert_eq!(
        authenticated.approver().device().device_id,
        fixture.approver.device_id()
    );
    assert_eq!(authenticated.transcript(), &fixture.transcript);
    assert_eq!(
        service.state.lock().unwrap().authenticated[&fixture.session_id()]
            .session_secret
            .as_bytes(),
        fixture.session_secret().as_bytes()
    );
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_some()
    );
    let verified = PairingClient::new()
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    verify_pairing_authorization_proposal(verified.proposal(), &fixture.transcript).unwrap();
    assert_terminal_replay(&service, fixture.qr_payload());

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn authorization_reconnect_before_confirmation_is_rejected() {
    let fixture = Fixture::new();
    let service = fixture.service();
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

    assert!(
        PairingClient::new()
            .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript,)
            .await
            .is_err()
    );
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

/// DEV-03: a second approver of the same account, holding a code whose session already
/// finished, is told the code was used rather than a generic refusal.
#[tokio::test]
#[cfg(windows)]
async fn a_finished_session_refuses_the_next_approver_as_a_used_code() {
    use hub_net::PairingServiceError;

    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let approver = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            approver.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Acknowledged).unwrap();

    assert!(matches!(
        PairingService::admit_pre_authorization(&service, approver.peer(), &fixture.transcript)
            .await,
        Err(PairingServiceError::SessionFinished)
    ));
}

#[cfg(windows)]
async fn authenticated_service(
    fixture: &Fixture,
) -> (
    PairingConfirmationService<PatternEntropy, FixedClock>,
    LiveAuthenticatedPeer,
) {
    authenticated_service_with(fixture, fixture.service()).await
}

/// The same C1 handoff on a service that holds a real bootstrap store, so the gate tests below
/// reach the comparison check instead of `BootstrapDisabled`.
#[cfg(windows)]
async fn authenticated_service_with_store(
    fixture: &Fixture,
    store: Arc<Store>,
) -> (
    PairingConfirmationService<PatternEntropy, FixedClock>,
    LiveAuthenticatedPeer,
) {
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(80),
        FixedClock::new(PairingNow::new(0, 0)),
        store,
    );
    authenticated_service_with(fixture, service).await
}

#[cfg(windows)]
async fn authenticated_service_with(
    fixture: &Fixture,
    service: PairingConfirmationService<PatternEntropy, FixedClock>,
) -> (
    PairingConfirmationService<PatternEntropy, FixedClock>,
    LiveAuthenticatedPeer,
) {
    service.manual_comparison_for_test();
    service.create_local(fixture.qr_payload()).unwrap();
    let peer = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            peer.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Acknowledged).unwrap();
    (service, peer)
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_an_authorization_request_before_any_comparison() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    assert!(matches!(
        service.authorization_proposal(peer.peer(), &request).await,
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_an_authorization_request_before_its_own_person_confirms() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let _commit = begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    assert!(matches!(
        service
            .confirm_comparison(peer.peer(), approver_confirm(&service, &fixture.transcript))
            .await
            .unwrap(),
        hub_net::PairingComparisonAnswer::Pending(_)
    ));
    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    assert!(matches!(
        service.authorization_proposal(peer.peer(), &request).await,
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_an_authorization_request_before_the_approver_confirms() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Match,
        )
        .unwrap();
    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    assert!(matches!(
        service.authorization_proposal(peer.peer(), &request).await,
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_withholds_its_tag_until_the_approver_tag_verifies() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let _commit = begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    assert!(matches!(
        service
            .confirm_comparison(peer.peer(), approver_confirm(&service, &fixture.transcript))
            .await
            .unwrap(),
        hub_net::PairingComparisonAnswer::Pending(_)
    ));
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Match,
        )
        .unwrap();
    assert!(matches!(
        service
            .confirm_comparison(peer.peer(), approver_confirm(&service, &fixture.transcript))
            .await
            .unwrap(),
        hub_net::PairingComparisonAnswer::Confirmed(_)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_a_bootstrap_for_a_session_without_a_confirmed_comparison() {
    use hub_core::pairing_bootstrap::{
        PairingBootstrapCiphertext, PairingBootstrapEnvelope, PairingBootstrapHash,
    };
    use hub_core::{ids::GovernanceOpId, wire::HpkeEncapsulation};

    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let (service, peer) = authenticated_service_with_store(&fixture, store).await;
    let envelope = PairingBootstrapEnvelope {
        version: WireVersion::new(),
        session_id: fixture.transcript.offer.session_id,
        transcript_digest: derive_pairing_transcript_digest(&fixture.transcript).unwrap(),
        authorization_operation_id: GovernanceOpId::from_bytes([1; 32]),
        bootstrap_hash: PairingBootstrapHash::from_bytes([2; 32]),
        encapsulation: HpkeEncapsulation::from_bytes([3; 32]),
        ciphertext: PairingBootstrapCiphertext::new(vec![4; 48]).unwrap(),
        ext: Default::default(),
    };

    // Awaiting: C1 finished and X1 has not started.
    assert!(matches!(
        service.bootstrap_transcript_for_peer(peer.peer(), fixture.session_id()),
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));
    assert!(matches!(
        service.prepare_bootstrap_for_peer(
            peer.peer(),
            fixture.transcript.clone(),
            PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
            envelope.clone(),
        ),
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));

    // Ready: X1 finished, neither person has answered.
    begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    assert!(matches!(
        service.bootstrap_transcript_for_peer(peer.peer(), fixture.session_id()),
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));
    assert!(matches!(
        service.prepare_bootstrap_for_peer(
            peer.peer(),
            fixture.transcript.clone(),
            PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
            envelope,
        ),
        Err(PairingConfirmationServiceError::ComparisonNotConfirmed)
    ));

    // After the full matching comparison the same call answers the transcript. The bootstrap
    // itself needs a real envelope and store; this test only owns the G-J2 gate.
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Match,
        )
        .unwrap();
    service
        .confirm_comparison(peer.peer(), approver_confirm(&service, &fixture.transcript))
        .await
        .unwrap();
    assert_eq!(
        service
            .bootstrap_transcript_for_peer(peer.peer(), fixture.session_id())
            .unwrap(),
        fixture.transcript
    );
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_ends_the_session_on_local_mismatch() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let _commit = begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    let confirm = approver_confirm(&service, &fixture.transcript);
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Mismatch,
        )
        .unwrap();
    assert!(matches!(
        service.confirm_comparison(peer.peer(), confirm).await,
        Err(PairingServiceError::ComparisonEnded)
    ));
    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    assert!(matches!(
        service.authorization_proposal(peer.peer(), &request).await,
        Err(PairingConfirmationServiceError::MissingAuthenticatedHandoff)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_ends_the_session_on_a_wrong_commitment_opening() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let mut events = service.subscribe_comparison_events();
    let commit = comparison_commit(&fixture.transcript, PairingNonce::from_bytes([0x33; 32]));
    service
        .begin_comparison(
            peer.peer(),
            commit,
            PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
        )
        .await
        .unwrap();
    // The reveal opens a different nonce than the commitment bound.
    assert!(matches!(
        service.finish_comparison(
            fixture.transcript.offer.session_id,
            hub_core::pairing::PairingComparisonReveal {
                version: WireVersion::new(),
                session_id: fixture.transcript.offer.session_id,
                transcript_digest: derive_pairing_transcript_digest(&fixture.transcript).unwrap(),
                role: PairingConfirmationRole::APPROVER,
                nonce: PairingNonce::from_bytes([0x44; 32]),
                ext: Default::default(),
            },
        ),
        Err(PairingServiceError::ComparisonInvalid)
    ));
    assert_ended(
        &mut events,
        crate::pairing_service::PairingComparisonEndReason::InvalidProof,
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_ends_the_session_on_a_second_comparison_commit() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    assert!(matches!(
        service
            .begin_comparison(
                peer.peer(),
                comparison_commit(&fixture.transcript, PairingNonce::from_bytes([0x34; 32])),
                PairingExporterSecret::try_from_bytes([73; 32]).unwrap(),
            )
            .await,
        Err(PairingServiceError::ComparisonEnded)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_ends_the_session_on_a_wrong_approver_tag() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let mut events = service.subscribe_comparison_events();
    let _commit = begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Match,
        )
        .unwrap();
    let mut confirm = approver_confirm(&service, &fixture.transcript);
    confirm.tag = hub_core::wire::PairingComparisonTag::from_bytes([0x99; 32]);
    assert!(matches!(
        service.confirm_comparison(peer.peer(), confirm).await,
        Err(PairingServiceError::ComparisonEnded)
    ));
    assert_ended(
        &mut events,
        crate::pairing_service::PairingComparisonEndReason::InvalidProof,
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_ends_the_session_on_a_wrong_tag_after_it_latched_confirmed() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let mut events = service.subscribe_comparison_events();
    let _commit = begin_comparison(&service, &fixture.transcript, peer.peer()).await;
    finish_comparison(&service, &fixture.transcript);
    service
        .answer_comparison(
            fixture.transcript.offer.session_id,
            crate::PairingComparisonDecision::Match,
        )
        .unwrap();
    let valid = approver_confirm(&service, &fixture.transcript);
    let mut wrong = valid.clone();
    wrong.tag = hub_core::wire::PairingComparisonTag::from_bytes([0x9a; 32]);
    assert!(matches!(
        service
            .confirm_comparison(peer.peer(), valid)
            .await
            .unwrap(),
        hub_net::PairingComparisonAnswer::Confirmed(_)
    ));
    assert!(matches!(
        service.confirm_comparison(peer.peer(), wrong).await,
        Err(PairingServiceError::ComparisonEnded)
    ));
    assert_ended(
        &mut events,
        crate::pairing_service::PairingComparisonEndReason::InvalidProof,
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_a_second_approver_and_keeps_the_first_session() {
    let fixture = Fixture::new();
    let (service, _peer) = authenticated_service(&fixture).await;
    let mut events = service.subscribe_comparison_events();
    let second = live_authenticated_peer(SecretKey::from_bytes(&[43; 32])).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let second_prepare = service.prepare_locked(
        second.peer(),
        fixture.transcript.clone(),
        exporter,
        confirmation,
    );
    // C1 completion terminally consumes the offer in the registry, so a second approver is
    // refused there before it can reach the authenticated handoff. The code stays spent.
    assert!(
        matches!(
            second_prepare,
            Err(PairingConfirmationServiceError::Registry(
                PairingSessionRegistryError::TerminalReplay
            ))
        ),
        "a second approver must be refused: {second_prepare:?}"
    );
    assert!(
        events.try_recv().is_err(),
        "a second approver must not end the first session"
    );
    assert!(
        service
            .authenticated_claim(fixture.transcript.offer.session_id)
            .unwrap()
            .is_some(),
        "the first approver's handoff must survive"
    );
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_from_a_code_refuses_c1_from_an_unpinned_endpoint_without_spending_the_budget() {
    let mut fixture = Fixture::new();
    fixture.transcript.offer.mode = PairingMode::INVITATION;
    fixture.transcript.challenge.mode = PairingMode::INVITATION;
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(80),
        FixedClock::new(PairingNow::new(10, 0)),
        store,
    );
    service.create_local(fixture.qr_payload()).unwrap();
    service
        .pin_approver(
            fixture.session_id(),
            IrohEndpointId::from_bytes(*fixture.approver_transport.public().as_bytes()),
        )
        .unwrap();

    let stranger = live_authenticated_peer(SecretKey::from_bytes(&[43; 32])).await;
    let confirmation =
        fixture.approver_confirmation(&PairingExporterSecret::try_from_bytes([72; 32]).unwrap());
    assert!(
        matches!(
            service.prepare_locked(
                stranger.peer(),
                fixture.transcript.clone(),
                PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
                confirmation.clone(),
            ),
            Err(PairingConfirmationServiceError::Registry(
                PairingSessionRegistryError::WrongApprover
            ))
        ),
        "a C1 from an endpoint the code did not name must be refused"
    );
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none(),
        "the stranger must not produce a handoff"
    );

    // The pinned approver's C1 still succeeds: the refusal spent none of the attempt budget.
    let approver = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let (_, pending) = service
        .prepare_locked(
            approver.peer(),
            fixture.transcript.clone(),
            PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Acknowledged).unwrap();
    assert_eq!(
        take_eventually(&service, fixture.session_id())
            .await
            .approver()
            .device()
            .device_id,
        fixture.approver.device_id()
    );
}

#[tokio::test]
#[cfg(windows)]
async fn forward_joiner_stays_unpinned_and_still_refuses_a_second_approver_as_a_used_code() {
    let fixture = Fixture::new();
    let (service, _peer) = authenticated_service(&fixture).await;
    let second = live_authenticated_peer(SecretKey::from_bytes(&[43; 32])).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let second_prepare = service.prepare_locked(
        second.peer(),
        fixture.transcript.clone(),
        exporter,
        confirmation,
    );
    // A forward joiner cannot know its approver, so it stays unpinned. The second approver is
    // not refused as a wrong endpoint; it is refused as the used code C1 already consumed.
    assert!(
        matches!(
            second_prepare,
            Err(PairingConfirmationServiceError::Registry(
                PairingSessionRegistryError::TerminalReplay
            ))
        ),
        "a forward joiner must refuse a second approver as a used code: {second_prepare:?}"
    );
    assert!(
        service
            .authenticated_claim(fixture.transcript.offer.session_id)
            .unwrap()
            .is_some(),
        "the first approver's handoff must survive"
    );
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_keeps_the_session_when_the_same_approver_redials() {
    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let redial = service.prepare_locked(
        peer.peer(),
        fixture.transcript.clone(),
        exporter,
        confirmation,
    );
    // The offered code is single-use after C1, and the first handoff is kept: a redial of the
    // same authenticated approver changes nothing.
    assert!(
        matches!(
            redial,
            Err(PairingConfirmationServiceError::Registry(
                PairingSessionRegistryError::TerminalReplay
            ))
        ),
        "the same approver's redial must be refused: {redial:?}"
    );
    assert!(
        service
            .authenticated_claim(fixture.transcript.offer.session_id)
            .unwrap()
            .is_some(),
        "the same approver's redial must keep the session"
    );
}

#[tokio::test]
#[cfg(windows)]
async fn joiner_refuses_a_profile_card_not_signed_by_the_approver_device() {
    use hub_core::{
        codec::CanonicalBytes,
        domain::ProfileDisplayName,
        limits::PROFILE_CARD_BYTES,
        profile_card::{ProfileCard, ProfileCardExt, ProfileCardUnsigned},
    };

    let fixture = Fixture::new();
    let (service, peer) = authenticated_service(&fixture).await;
    let mut events = service.subscribe_comparison_events();
    let wrong_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(31)).unwrap();
    let card = wrong_device
        .sign_profile_card(ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: fixture.transcript.challenge.requested_account_id,
            manifest_id: fixture.transcript.challenge.approver_manifest_id,
            manifest_generation: 1,
            signer_device_id: wrong_device.device_id(),
            signer_device_generation: wrong_device.generation(),
            signer_public_key: wrong_device.signing_key().public_key(),
            profile_revision: 1,
            display_name: ProfileDisplayName::new("Not the approver".to_owned()).unwrap(),
            about: None,
            status: None,
            issued_at_ms: 1,
            ext: ProfileCardExt::default(),
        })
        .unwrap();
    let digest = derive_pairing_transcript_digest(&fixture.transcript).unwrap();
    let commit = hub_core::pairing::PairingComparisonCommit {
        version: WireVersion::new(),
        session_id: fixture.transcript.offer.session_id,
        transcript_digest: digest,
        commitment: hub_crypto::pairing::pairing_comparison_commitment(
            fixture.transcript.offer.session_id,
            digest,
            PairingNonce::from_bytes([0x35; 32]),
        ),
        approver_profile: Some(
            CanonicalBytes::<ProfileCard, PROFILE_CARD_BYTES>::from_value(&card).unwrap(),
        ),
        ext: Default::default(),
    };
    assert!(matches!(
        service
            .begin_comparison(
                peer.peer(),
                commit,
                PairingExporterSecret::try_from_bytes([74; 32]).unwrap(),
            )
            .await,
        Err(PairingServiceError::ComparisonInvalid)
    ));
    assert_ended(
        &mut events,
        crate::pairing_service::PairingComparisonEndReason::InvalidProof,
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
#[cfg(windows)]
async fn same_approver_reconnect_gets_exact_device_signed_proposal() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let clock = FixedClock::new(PairingNow::new(10, 0));
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(80),
        clock.clone(),
        Arc::clone(&store),
    );
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();
    let approver = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            approver.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Acknowledged).unwrap();

    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    let proposal = service
        .authorization_proposal(approver.peer(), &request)
        .await
        .unwrap();
    verify_pairing_authorization_proposal(&proposal, &fixture.transcript).unwrap();
    let initial_route = proposal
        .initial_route
        .as_ref()
        .expect("production pairing proposal carries the joiner's signed route");
    assert_eq!(initial_route.unsigned.account_id, fixture.root.account_id());
    assert_eq!(
        initial_route.unsigned.device_id,
        fixture.initiator.device_id()
    );
    assert_eq!(initial_route.unsigned.route_generation, 1);
    assert_eq!(initial_route.unsigned.issued_at_ms, 10);
    assert_eq!(
        initial_route.unsigned.expires_at_ms,
        10 + PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS
    );
    assert!(!initial_route.unsigned.direct_addresses.is_empty());
    let staged = store.pending_paired_identity().unwrap().unwrap();
    assert!(staged.matches_authorization(&fixture.transcript, &proposal));
    assert_eq!(
        staged.iroh_endpoint_id(),
        fixture.transcript.offer.initiator_endpoint_id
    );
    assert_eq!(staged.initial_route(), proposal.initial_route.as_ref());
    let vault = store
        .vault()
        .unlock_device_platform_user(VaultKey::new(
            proposal.requested_account_id,
            VaultRecordKind::Device,
        ))
        .await
        .unwrap();
    assert_eq!(vault.device().device_id(), fixture.initiator.device_id());
    assert_eq!(
        &*vault.iroh_endpoint_secret().to_bytes(),
        &fixture.initiator_transport.to_bytes()
    );
    vault.lock();
    clock.set(PairingNow::new(20, 1));
    assert_eq!(
        service
            .authorization_proposal(approver.peer(), &request)
            .await
            .unwrap(),
        proposal
    );

    let mut changed_request = request.clone();
    changed_request.expires_at_ms += 1;
    assert!(matches!(
        service
            .authorization_proposal(approver.peer(), &changed_request)
            .await,
        Err(PairingConfirmationServiceError::AuthorizationRequestMismatch)
    ));

    let wrong = live_authenticated_peer(SecretKey::from_bytes(&[99; 32])).await;
    assert!(matches!(
        service.authorization_proposal(wrong.peer(), &request).await,
        Err(PairingConfirmationServiceError::AuthenticatedPeerMismatch)
    ));
}

#[test]
fn pairing_initial_route_rejects_zero_and_overflow_clocks() {
    let fixture = Fixture::new();
    assert!(matches!(
        super::pairing_initial_route(&fixture.initiator, &fixture.transcript, 0),
        Err(PairingConfirmationServiceError::InvalidInitialRouteLifetime)
    ));
    assert!(matches!(
        super::pairing_initial_route(&fixture.initiator, &fixture.transcript, u64::MAX),
        Err(PairingConfirmationServiceError::InvalidInitialRouteLifetime)
    ));
}

#[tokio::test]
#[cfg(windows)]
async fn durable_authorization_stage_renews_matching_handoff_once() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let clock = FixedClock::new(PairingNow::new(0, 0));
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(81),
        clock.clone(),
        store,
    );
    let mut staged = service.subscribe_authorization_staged();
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
            &mut PatternEntropy(74),
        )
        .await
        .unwrap();
    take_eventually(&service, fixture.session_id()).await;

    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    let wrong = live_authenticated_peer(SecretKey::from_bytes(&[99; 32])).await;
    assert!(matches!(
        service.authorization_proposal(wrong.peer(), &request).await,
        Err(PairingConfirmationServiceError::AuthenticatedPeerMismatch)
    ));
    assert_eq!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .unwrap()
            .expires_at_monotonic_ms(),
        PAIRING_SESSION_CONTROL_TTL_MS
    );
    assert!(matches!(
        staged.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    clock.set(PairingNow::new(1, 1));
    pairing
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    let renewed_expiry = PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS + 1;
    assert_eq!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .unwrap()
            .expires_at_monotonic_ms(),
        renewed_expiry
    );
    assert_eq!(
        staged.recv().await.unwrap().session_id,
        fixture.session_id()
    );

    clock.set(PairingNow::new(2, 2));
    pairing
        .request_authorization_proposal(&client, router.endpoint().addr(), &fixture.transcript)
        .await
        .unwrap();
    assert_eq!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .unwrap()
            .expires_at_monotonic_ms(),
        renewed_expiry
    );
    assert!(matches!(
        staged.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms + 1,
        PAIRING_SESSION_CONTROL_TTL_MS + 1,
    ));
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_some()
    );
    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms + 2,
        renewed_expiry,
    ));
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}

/// #5: a proposal whose caller is cancelled once the attempt is bound (the handler's timeout
/// firing during the keystore publish) still ends staged, and the next proposal answers the
/// staged one instead of a conflict that would wedge the attempt.
#[tokio::test]
#[cfg(windows)]
async fn a_proposal_cancelled_after_the_bind_still_stages_its_identity() {
    let fixture = Fixture::new();
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(Some(directory.path())).unwrap());
    let clock = FixedClock::new(PairingNow::new(0, 0));
    let service = PairingConfirmationService::with_bootstrap_store(
        Arc::clone(&fixture.initiator),
        IrohEndpointSecret::from_bytes(fixture.initiator_transport.to_bytes()),
        PatternEntropy(82),
        clock.clone(),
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
    PairingClient::new()
        .confirm(
            &client,
            router.endpoint().addr(),
            &fixture.transcript,
            &fixture.session_secret(),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(75),
        )
        .await
        .unwrap();
    take_eventually(&service, fixture.session_id()).await;
    client.close().await;
    clock.set(PairingNow::new(1, 1));

    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    let approver = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let proposing = {
        let (service, peer, request) = (service.clone(), approver.peer(), request.clone());
        tokio::spawn(async move { service.authorization_proposal(peer, &request).await })
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        while store
            .bound_pairing_identity(fixture.session_id())
            .unwrap()
            .is_none()
        {
            assert!(
                !proposing.is_finished(),
                "the proposal ends only after its bind"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the attempt binds");
    proposing.abort();
    let staged = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(staged) = store.pending_paired_identity().unwrap() {
                return staged;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the cancelled proposal's staging finishes");
    let retried = service
        .authorization_proposal(approver.peer(), &request)
        .await
        .unwrap();
    assert_eq!(&retried, staged.proposal());

    router.shutdown().await.unwrap();
}

#[tokio::test]
#[cfg(windows)]
async fn authenticated_handoff_expires_at_monotonic_deadline() {
    let fixture = Fixture::new();
    let (service, clock) = fixture.service_with_clock();
    service.create_local(fixture.qr_payload()).unwrap();
    // The approver side confirms the comparison out of band
    // (`pairing_comparison::confirmed_for_test`); this joiner takes it as confirmed too.
    service.auto_match_comparisons_for_test();
    let approver = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([73; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            approver.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Acknowledged).unwrap();

    let claim = service
        .authenticated_claim(fixture.session_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        claim.expires_at_monotonic_ms(),
        PAIRING_SESSION_CONTROL_TTL_MS
    );
    let request = PairingAuthorizationRequest::for_transcript(&fixture.transcript).unwrap();
    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms + 1,
        PAIRING_SESSION_CONTROL_TTL_MS - 1,
    ));
    service
        .authorization_proposal(approver.peer(), &request)
        .await
        .unwrap();
    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms + 2,
        PAIRING_SESSION_CONTROL_TTL_MS,
    ));
    assert!(matches!(
        service
            .authorization_proposal(approver.peer(), &request)
            .await,
        Err(PairingConfirmationServiceError::ExpiredAuthenticatedHandoff)
    ));
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn expired_iroh_session_leaves_endpoints_clean_for_fresh_qr_retry() {
    let fixture = Fixture::new();
    let (service, clock) = fixture.service_with_clock();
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

    clock.set(PairingNow::new(
        fixture.transcript.offer.expires_at_ms,
        PAIRING_SESSION_CONTROL_TTL_MS,
    ));
    assert!(
        PairingClient::new()
            .confirm(
                &client,
                router.endpoint().addr(),
                &fixture.transcript,
                &fixture.session_secret(),
                fixture.approver.encryption_key(),
                &mut PatternEntropy(90),
            )
            .await
            .is_err()
    );
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );

    let retry_session = PairingSessionId::from_bytes([90; 16]);
    let mut retry_transcript = fixture.transcript.clone();
    retry_transcript.offer.session_id = retry_session;
    retry_transcript.offer.expires_at_ms = fixture.transcript.offer.expires_at_ms * 2;
    retry_transcript.offer.initiator_nonce = PairingNonce::from_bytes([91; 32]);
    retry_transcript.challenge.session_id = retry_session;
    retry_transcript.challenge.approver_nonce = PairingNonce::from_bytes([92; 32]);
    retry_transcript.challenge.manifest_authority = fixture.manifest_authority(retry_session);
    service
        .create_local(PairingQrPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            offer: retry_transcript.offer.clone(),
            session_secret: PairingSessionSecret::from_bytes([93; 32]),
        })
        .unwrap();
    PairingClient::new()
        .confirm(
            &client,
            router.endpoint().addr(),
            &retry_transcript,
            &PairingSessionSecret::from_bytes([93; 32]),
            fixture.approver.encryption_key(),
            &mut PatternEntropy(94),
        )
        .await
        .unwrap();
    take_eventually(&service, retry_session).await;

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn pairing_rejects_wrong_code_and_replay() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([71; 32]).unwrap();
    let confirmation = seal_pairing_confirmation(
        &PairingSessionSecret::from_bytes([99; 32]),
        &exporter,
        &fixture.transcript,
        PairingConfirmationRole::APPROVER,
        &mut PatternEntropy(70),
    )
    .unwrap();

    assert!(
        service
            .prepare_locked(
                live.peer(),
                fixture.transcript.clone(),
                exporter,
                confirmation,
            )
            .is_err()
    );
    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
async fn failed_response_delivery_leaves_no_handoff_and_terminally_consumes_session() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([72; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();

    PairingService::finalize(&service, pending, PairingResponseDelivery::Failed).unwrap();

    assert!(
        service
            .authenticated_claim(fixture.session_id())
            .unwrap()
            .is_none()
    );
    assert_terminal_replay(&service, fixture.qr_payload());
}

#[tokio::test]
async fn changed_offer_failure_releases_claim_for_clean_retry() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;

    let mut changed = fixture.transcript.clone();
    changed.offer.expires_at_ms += 1;
    let changed_exporter = PairingExporterSecret::try_from_bytes([74; 32]).unwrap();
    let changed_confirmation = seal_pairing_confirmation(
        &fixture.session_secret(),
        &changed_exporter,
        &changed,
        PairingConfirmationRole::APPROVER,
        &mut PatternEntropy(70),
    )
    .unwrap();
    assert!(
        service
            .prepare_locked(live.peer(), changed, changed_exporter, changed_confirmation,)
            .is_err()
    );

    let exporter = PairingExporterSecret::try_from_bytes([75; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Failed).unwrap();
}

#[tokio::test]
async fn dropped_prepare_guard_releases_reservation_for_retry() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let reserved = service
        .reserve_for_prepare(live.peer(), &fixture.transcript)
        .unwrap();
    drop(ReservedClaimGuard::new(&service, reserved));

    let exporter = PairingExporterSecret::try_from_bytes([76; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Failed).unwrap();
}

#[tokio::test]
async fn handoff_capacity_is_reserved_before_response_and_releases_claim() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;
    {
        let mut state = service.state.lock().unwrap();
        for marker in 1..=MAX_AUTHENTICATED_HANDOFFS {
            state.pending_handoffs.insert(PairingSessionId::from_bytes(
                [u8::try_from(marker).unwrap(); 16],
            ));
        }
    }
    let exporter = PairingExporterSecret::try_from_bytes([77; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    assert!(matches!(
        service.prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        ),
        Err(PairingConfirmationServiceError::AuthenticatedHandoffLimit)
    ));

    {
        let mut state = service.state.lock().unwrap();
        state.pending_handoffs.clear();
        for marker in 1..=MAX_AUTHENTICATED_HANDOFFS {
            state.bootstrapping.insert(PairingSessionId::from_bytes(
                [u8::try_from(marker).unwrap(); 16],
            ));
        }
    }
    let exporter = PairingExporterSecret::try_from_bytes([78; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    assert!(matches!(
        service.prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        ),
        Err(PairingConfirmationServiceError::AuthenticatedHandoffLimit)
    ));

    service.state.lock().unwrap().bootstrapping.clear();
    let exporter = PairingExporterSecret::try_from_bytes([79; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let (_, pending) = service
        .prepare_locked(
            live.peer(),
            fixture.transcript.clone(),
            exporter,
            confirmation,
        )
        .unwrap();
    PairingService::finalize(&service, pending, PairingResponseDelivery::Failed).unwrap();
}

#[tokio::test]
async fn poisoned_state_rejects_pairing_without_unwinding() {
    let fixture = Fixture::new();
    let service = fixture.service();
    service.create_local(fixture.qr_payload()).unwrap();
    let live = live_authenticated_peer(fixture.approver_transport.clone()).await;
    let exporter = PairingExporterSecret::try_from_bytes([73; 32]).unwrap();
    let confirmation = fixture.approver_confirmation(&exporter);
    let admission =
        PairingService::admit_pre_authorization(&service, live.peer(), &fixture.transcript)
            .await
            .unwrap();
    let poisoned = service.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = poisoned.state.lock().unwrap();
        panic!("poison pairing state");
    }));

    let result = PairingService::prepare(
        &service,
        admission,
        live.peer(),
        fixture.transcript.clone(),
        Vec::new(),
        exporter,
        confirmation,
    )
    .await;
    assert!(matches!(result, Err(PairingServiceError::Rejected)));
}

#[test]
fn local_session_rejects_mismatched_initiator_bundle() {
    let fixture = Fixture::new();
    let service = fixture.service();
    let mut payload = fixture.qr_payload();
    payload.offer.initiator_device_id = DeviceId::from_bytes([99; 32]);
    assert!(matches!(
        service.create_local(payload),
        Err(PairingConfirmationServiceError::InitiatorKeyMismatch)
    ));
}

async fn take_eventually<E, C>(
    service: &PairingConfirmationService<E, C>,
    session_id: PairingSessionId,
) -> crate::AuthenticatedPairingClaim
where
    E: EntropySource,
    C: PairingClock,
{
    for _ in 0..50 {
        if let Some(authenticated) = service.authenticated_claim(session_id).unwrap() {
            return authenticated;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("authenticated pairing handoff was not produced");
}

#[cfg(windows)]
fn comparison_commit(
    transcript: &PairingPreAuthorizationTranscript,
    approver_nonce: hub_core::wire::PairingNonce,
) -> hub_core::pairing::PairingComparisonCommit {
    let digest = derive_pairing_transcript_digest(transcript).unwrap();
    hub_core::pairing::PairingComparisonCommit {
        version: hub_core::wire::WireVersion::new(),
        session_id: transcript.offer.session_id,
        transcript_digest: digest,
        commitment: hub_crypto::pairing::pairing_comparison_commitment(
            transcript.offer.session_id,
            digest,
            approver_nonce,
        ),
        approver_profile: None,
        ext: Default::default(),
    }
}

#[cfg(windows)]
async fn begin_comparison(
    service: &PairingConfirmationService<PatternEntropy, FixedClock>,
    transcript: &PairingPreAuthorizationTranscript,
    peer: AuthenticatedTransportPeer,
) -> hub_core::pairing::PairingComparisonCommit {
    let commit = comparison_commit(transcript, PairingNonce::from_bytes([0x33; 32]));
    service
        .begin_comparison(
            peer,
            commit.clone(),
            PairingExporterSecret::try_from_bytes([72; 32]).unwrap(),
        )
        .await
        .unwrap();
    commit
}

#[cfg(windows)]
fn finish_comparison(
    service: &PairingConfirmationService<PatternEntropy, FixedClock>,
    transcript: &PairingPreAuthorizationTranscript,
) {
    service
        .finish_comparison(
            transcript.offer.session_id,
            hub_core::pairing::PairingComparisonReveal {
                version: WireVersion::new(),
                session_id: transcript.offer.session_id,
                transcript_digest: derive_pairing_transcript_digest(transcript).unwrap(),
                role: PairingConfirmationRole::APPROVER,
                nonce: PairingNonce::from_bytes([0x33; 32]),
                ext: Default::default(),
            },
        )
        .unwrap();
}

#[cfg(windows)]
fn approver_confirm(
    service: &PairingConfirmationService<PatternEntropy, FixedClock>,
    transcript: &PairingPreAuthorizationTranscript,
) -> hub_core::pairing::PairingComparisonConfirm {
    service.comparison_confirm_for_test(
        transcript.offer.session_id,
        PairingConfirmationRole::APPROVER,
    )
}

#[cfg(windows)]
fn assert_ended(
    events: &mut tokio::sync::broadcast::Receiver<crate::pairing_service::PairingComparisonEvent>,
    expected: crate::pairing_service::PairingComparisonEndReason,
) {
    loop {
        match events.try_recv() {
            Ok(crate::pairing_service::PairingComparisonEvent::Ended(reason)) => {
                assert_eq!(reason, expected);
                return;
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                panic!("no comparison-ended event was broadcast")
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                panic!("the comparison event channel closed")
            }
        }
    }
}

fn assert_terminal_replay(
    service: &PairingConfirmationService<PatternEntropy, FixedClock>,
    payload: PairingQrPayload,
) {
    assert!(matches!(
        service.create_local(payload),
        Err(PairingConfirmationServiceError::Registry(
            PairingSessionRegistryError::TerminalReplay
        ))
    ));
}

pub(crate) struct Fixture {
    pub(crate) root: RootSigningKey,
    pub(crate) initiator_transport: SecretKey,
    pub(crate) approver_transport: SecretKey,
    pub(crate) initiator: Arc<DeviceKeyBundle>,
    pub(crate) approver: Arc<DeviceKeyBundle>,
    pub(crate) transcript: PairingPreAuthorizationTranscript,
}

impl Fixture {
    const SESSION_SECRET: [u8; 32] = [60; 32];

    pub(crate) fn new() -> Self {
        let initiator_transport = SecretKey::from_bytes(&[41; 32]);
        let approver_transport = SecretKey::from_bytes(&[42; 32]);
        let initiator = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap());
        let approver = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap());
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let proof = approver_proof(&root, &approver, &approver_transport);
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
                BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("127.0.0.1:4040".to_owned())
                    .unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            initiator_nonce: PairingNonce::from_bytes([43; 32]),
        };
        let manifest = proof.manifest.decode().unwrap();
        let entry = &manifest.id_body.active_devices.as_slice()[0];
        let manifest_authority = pairing_manifest_authority(&proof, &approver, session_id);
        let challenge = PairingApproverChallenge {
            version: WireVersion::new(),
            mode: PairingMode::QR,
            session_id,
            requested_account_id: root.account_id(),
            approver_endpoint_id: IrohEndpointId::from_bytes(
                *approver_transport.public().as_bytes(),
            ),
            approver_device_id: approver.device_id(),
            approver_device_generation: approver.generation(),
            approver_manifest_id: proof.manifest.decode().unwrap().manifest_id,
            approver_encryption_public_key: entry.encryption_public_key,
            approver_route: None,
            approver_nonce: PairingNonce::from_bytes([44; 32]),
            manifest_authority,

            ext: Default::default(),
        };
        Self {
            root,
            initiator_transport,
            approver_transport,
            initiator,
            approver,
            transcript: PairingPreAuthorizationTranscript {
                version: WireVersion::new(),
                offer,
                challenge,
            },
        }
    }

    fn service(&self) -> PairingConfirmationService<PatternEntropy, FixedClock> {
        self.service_with_clock().0
    }

    fn service_with_clock(
        &self,
    ) -> (
        PairingConfirmationService<PatternEntropy, FixedClock>,
        FixedClock,
    ) {
        let clock = FixedClock::new(PairingNow::new(0, 0));
        let service = PairingConfirmationService::new(
            Arc::clone(&self.initiator),
            PatternEntropy(80),
            clock.clone(),
        );
        (service, clock)
    }

    pub(crate) fn qr_payload(&self) -> PairingQrPayload {
        PairingQrPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            offer: self.transcript.offer.clone(),
            session_secret: self.session_secret(),
        }
    }

    pub(crate) fn session_secret(&self) -> PairingSessionSecret {
        PairingSessionSecret::from_bytes(Self::SESSION_SECRET)
    }

    pub(crate) fn session_id(&self) -> PairingSessionId {
        self.transcript.offer.session_id
    }

    fn manifest_authority(&self, session_id: PairingSessionId) -> ManifestAuthorityCarrier {
        let proof = approver_proof(&self.root, &self.approver, &self.approver_transport);
        pairing_manifest_authority(&proof, &self.approver, session_id)
    }

    fn approver_confirmation(
        &self,
        exporter: &PairingExporterSecret,
    ) -> hub_core::pairing::PairingConfirmation {
        seal_pairing_confirmation(
            &self.session_secret(),
            exporter,
            &self.transcript,
            PairingConfirmationRole::APPROVER,
            &mut PatternEntropy(70),
        )
        .unwrap()
    }
}

mod bootstrap;

/// The approver's signed pairing binding over its inline manifest proof.
pub(crate) fn pairing_manifest_authority(
    proof: &ManifestGovernanceProof,
    approver: &DeviceKeyBundle,
    session_id: PairingSessionId,
) -> ManifestAuthorityCarrier {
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
            commitment,
        })
        .unwrap();
    ManifestAuthorityCarrier {
        version: WireVersion::new(),
        binding,
        inline_manifest_proof: Some(
            ManifestProofBytes::new(encode_canonical_body(proof).unwrap()).unwrap(),
        ),
    }
}

fn approver_proof(
    root: &RootSigningKey,
    approver: &DeviceKeyBundle,
    transport: &SecretKey,
) -> ManifestGovernanceProof {
    let authorize = root
        .authorize_device(
            approver,
            IrohEndpointId::from_bytes(*transport.public().as_bytes()),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let governance =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize)).unwrap();
    ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(governance.authority_snapshot().unwrap().manifest().clone()),
        )
        .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(vec![authorize]).unwrap(),
        checkpoint: None,
    }
}

#[derive(Debug)]
struct AcceptConnection;

impl HubProtocolHandler for AcceptConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        Ok(())
    }
}

struct LiveAuthenticatedPeer {
    peer: AuthenticatedTransportPeer,
    _connection: HubConnection,
    _client: IrohEndpoint,
    _router: Router,
}

impl LiveAuthenticatedPeer {
    fn peer(&self) -> AuthenticatedTransportPeer {
        self.peer
    }
}

async fn live_authenticated_peer(server_secret: SecretKey) -> LiveAuthenticatedPeer {
    let server = EndpointConfig::new(server_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, AcceptConnection)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[250; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::Pairing)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    LiveAuthenticatedPeer {
        peer: AuthenticatedTransportPeer::from_connection(&connection),
        _connection: connection,
        _client: client,
        _router: router,
    }
}

impl fmt::Debug for Fixture {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Fixture([REDACTED])")
    }
}

/// A device that slept: the monotonic clock stood still, the wall clock did not.
#[test]
fn the_system_clock_follows_the_wall_after_a_sleep() {
    let clock = crate::SystemPairingClock {
        // As far from the wall as a service that has run for an hour and slept since.
        started_at: std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(1))
            .unwrap(),
    };
    let before = hub_core::time::unix_now_ms_saturating();
    let now = crate::PairingClock::now(&clock);
    assert!(now.wall_ms() >= before && now.wall_ms() <= before + 5_000);
    assert!((1_000..6_000).contains(&now.monotonic_ms()));
}
