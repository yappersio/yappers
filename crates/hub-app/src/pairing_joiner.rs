//! New-device pairing listener, account catch-up, and device-only adoption.

use std::{
    fmt,
    future::{Future, pending},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    bounded::{BoundedString, LimitError},
    ids::{IrohEndpointId, PairingSessionId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, DIRECT_ADDRESS_STRING_BYTES,
        PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS, PAIRING_INVITATION_DELIVERY_WINDOW_MS,
        PAIRING_SESSION_CONTROL_TTL_MS, RELAY_URL_BYTES,
    },
    pairing::{
        PairingDirectAddresses, PairingInvitation, PairingQrPayload, PairingRelayUrls,
        PairingSessionOffer, PairingSessionSecret,
    },
    pairing_code::{PairingCodeError, encode_pairing_qr},
    wire::{PairingMode, PairingNonce, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret, OsEntropy,
    VaultError,
};
use hub_net::{
    AttemptRelayTrust, CustomRelays, EndpointBindError, EndpointConfig, EndpointHintError,
    EndpointMode, HubProtocol, HubRouter, HubRouterBuildError, HubRouterBuilder, IrohSecretKey,
    PairingClient, PairingClientError, PairingHandler, RelayChoice,
    endpoint_addr_from_device_route,
};
use hub_store::{DeviceRouteStoreError, LocalIdentity, PairingBootstrapStoreError, StoreError};
use tokio::sync::broadcast;
use zeroize::{Zeroize, Zeroizing};

use crate::pairing_address::{pairing_address, pairing_relay_wait};
use crate::pairing_service::{
    PairingAuthorizationStaged, PairingComparisonEndReason, PairingComparisonEvent,
    PairingDeviceLimitReached, PairingValidationStarted,
};
use crate::{
    DeviceCatalogError, HubApp, PairingBootstrapInstalled, PairingCatchUpError,
    PairingCatchUpReport, PairingConfirmationService, PairingConfirmationServiceError,
    PairingRuntimeError, SystemPairingClock,
};

mod recovery;
pub use recovery::{
    PairingRecoveryError, PairingRecoveryKind, PairingRecoveryStatus, PendingPairingRecovery,
};

/// How long a pairing start waits for its new endpoint's home relay
/// ([`hub_net::wait_until_reachable`]) before it builds the code. A public
/// endpoint names its direct addresses without one, so it waits ten seconds;
/// a relay-only one (privacy mode) has nothing else a code could name, so it
/// waits longer and then fails with [`DevicePairingError::NetworkNotReady`]
/// (swarm chaos run 2026-10-14: a relay-only joiner's home relay took longer
/// than ten seconds, and its code failed as an invalid payload).
pub const PAIRING_RELAY_ONLY_WAIT: Duration = Duration::from_secs(20);
pub(crate) const PAIRING_PUBLIC_RELAY_WAIT: Duration = Duration::from_secs(10);
/// SW-17: an authorized joiner waits this long for the approver's bootstrap, then asks for it
/// itself through pairing recovery -- the approver may have crashed after it authorized this
/// device and before it sent the bootstrap. The approver's recovery admission takes two asks a
/// minute from one peer, so later asks are 30 s apart; each ask is bounded.
const RUNNING_RECOVERY_FIRST_ASK: Duration = Duration::from_secs(10);
const RUNNING_RECOVERY_ASK_INTERVAL: Duration = Duration::from_secs(30);
const RUNNING_RECOVERY_ASK_TIMEOUT: Duration = Duration::from_secs(20);

fn recovery_first_ask(session_id: PairingSessionId) -> Duration {
    #[cfg(test)]
    if let Some(delay) = short_recovery_first_asks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id)
        .copied()
    {
        return delay;
    }
    let _ = session_id;
    RUNNING_RECOVERY_FIRST_ASK
}

/// Test-only: the next recovery ask for this attempt starts after `delay` instead of 10 s.
#[cfg(all(test, windows))]
pub(crate) fn shorten_recovery_first_ask_for_test(session_id: PairingSessionId, delay: Duration) {
    short_recovery_first_asks()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, delay);
}

#[cfg(test)]
fn short_recovery_first_asks()
-> &'static std::sync::Mutex<std::collections::BTreeMap<PairingSessionId, Duration>> {
    static SHORT: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<PairingSessionId, Duration>>,
    > = std::sync::OnceLock::new();
    SHORT.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
}

#[cfg(test)]
fn invitation_for_joiner_test() -> hub_core::pairing::PairingInvitation {
    use hub_core::bounded::BoundedString;
    hub_core::pairing::PairingInvitation {
        version: WireVersion::new(),
        mode: PairingMode::INVITATION,
        session_id: hub_core::ids::PairingSessionId::from_bytes([0x60; 16]),
        expires_at_ms: wall_time_ms().unwrap() + 300_000,
        approver_endpoint_id: IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(&[0x61; 32]).public().as_bytes(),
        ),
        direct_addresses: PairingDirectAddresses::new(vec![
            BoundedString::new("127.0.0.1:9".to_owned()).unwrap(),
        ])
        .unwrap(),
        relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
        session_secret: PairingSessionSecret::from_bytes([0x62; 32]),
        ext: Default::default(),
    }
}

#[cfg(test)]
#[tokio::test]
async fn joiner_from_a_code_uses_its_session_id_and_invitation_mode() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let invitation = invitation_for_joiner_test();
    let session_id = invitation.session_id;
    let pending = PendingDevicePairing::start_from_invitation(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &RelayChoice::Default,
        invitation,
    )
    .await
    .unwrap();
    assert_eq!(pending.session_id(), session_id);
    assert!(
        pending.pairing_code().is_none(),
        "a join started from a code shows no hubpair: code"
    );
    let offer = pending
        .invitation_offer_for_test()
        .expect("a join from a code delivers its offer");
    assert_eq!(offer.session_id, session_id);
    assert_eq!(offer.mode, PairingMode::INVITATION);
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        pending.complete_until(std::future::ready(()), |_| {}),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(DevicePairingError::Cancelled)));
}

#[cfg(test)]
#[tokio::test]
async fn discard_intent_failure_still_shuts_down_pairing_router() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let pending = PendingDevicePairing::start(
        Arc::clone(&app),
        EndpointMode::LocalOnly,
        &hub_net::RelayChoice::Default,
    )
    .await
    .unwrap();
    let endpoint = pending.router.endpoint().clone();
    std::fs::create_dir(directory.path().join("pairing-attempt.current.tmp")).unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        pending.complete_until(std::future::ready(()), |_| {}),
    )
    .await
    .unwrap();
    assert!(matches!(result, Err(DevicePairingError::Store(_))));
    assert!(endpoint.is_closed());
    assert!(
        !app.store()
            .current_pairing_attempt()
            .unwrap()
            .unwrap()
            .discarding
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicePairingReport {
    pub identity: LocalIdentity,
    pub catch_up: PairingCatchUpReport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePairingProgress {
    /// #79: a code-based join is handing its offer to the device that showed the code.
    ReachingApprover,
    ComparingWords(crate::PairingComparisonPrompt),
    WordsConfirmed,
    CatchingUp,
    Installing,
}

/// The joiner's comparison answers during a running attempt.
#[derive(Clone)]
pub struct PairingComparisonHandle {
    service: PairingConfirmationService<OsEntropy, SystemPairingClock>,
    session_id: PairingSessionId,
}

impl PairingComparisonHandle {
    #[must_use]
    pub const fn session_id(&self) -> PairingSessionId {
        self.session_id
    }

    pub fn answer(
        &self,
        decision: crate::PairingComparisonDecision,
    ) -> Result<(), PairingConfirmationServiceError> {
        self.service.answer_comparison(self.session_id, decision)
    }
}

impl fmt::Debug for PairingComparisonHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingComparisonHandle")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

pub struct PendingDevicePairing {
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    router: HubRouter,
    validation_started: broadcast::Receiver<PairingValidationStarted>,
    authorization_staged: broadcast::Receiver<PairingAuthorizationStaged>,
    bootstrap_installs: broadcast::Receiver<PairingBootstrapInstalled>,
    device_limit_refusals: broadcast::Receiver<PairingDeviceLimitReached>,
    comparison_events: broadcast::Receiver<crate::pairing_service::PairingComparisonEvent>,
    /// Comparison words that arrived while another event of this session was awaited.
    early_words: Option<crate::pairing_service::PairingComparisonEvent>,
    comparison_service: PairingConfirmationService<OsEntropy, SystemPairingClock>,
    session_id: PairingSessionId,
    expires_at_ms: u64,
    pairing_code: Option<Zeroizing<String>>,
    /// UX-2: the short code standing for `pairing_code`, retired when the attempt ends.
    short_code: Option<crate::PublishedPairingShortCode>,
    /// #79: the X0 this attempt must deliver before the approver dials it.
    invitation: Option<InvitationDelivery>,
    /// The code's relay, trusted toward the code's approver for this attempt only.
    _invitation_relay_trust: Option<AttemptRelayTrust>,
    /// When the code was made: every wait of the attempt ends by [`stage_deadline`]'s overall
    /// bound from here.
    started: tokio::time::Instant,
}

struct InvitationDelivery {
    approver: hub_net::IrohEndpointAddr,
    offer: PairingSessionOffer,
}

impl PendingDevicePairing {
    /// Starts a pairing on `relays`, with the default relays beside custom ones: short and
    /// attended, with no fallback task, a custom relay that is down must not leave the code
    /// without a home relay.
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
    ) -> Result<Self, DevicePairingError> {
        Self::start_on(
            app,
            mode,
            relays.with_default_relays(),
            &hub_net::last_resort_relay_map(),
        )
        .await
    }

    /// #79: starts a join from the existing device's `hubjoin:` code. The offer uses the
    /// code's session id and secret, and only the code's approver endpoint is accepted.
    pub async fn start_from_invitation(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
        invitation: PairingInvitation,
    ) -> Result<Self, DevicePairingError> {
        Self::start_inner(
            app,
            mode,
            relays.with_default_relays(),
            &hub_net::last_resort_relay_map(),
            Some(invitation),
        )
        .await
    }

    /// [`Self::start`] on exactly `relays`, with `last_resort` added when none of them
    /// connects (Wave R3), except in privacy mode (`hub_net::last_resort_allowed`), where
    /// the start fails as [`DevicePairingError::NetworkNotReady`] instead.
    async fn start_on(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: RelayChoice,
        last_resort: &iroh::RelayMap,
    ) -> Result<Self, DevicePairingError> {
        Self::start_inner(app, mode, relays, last_resort, None).await
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: RelayChoice,
        last_resort: &iroh::RelayMap,
        invitation: Option<PairingInvitation>,
    ) -> Result<Self, DevicePairingError> {
        if app.store().local_identity()?.is_some() {
            return Err(DevicePairingError::IdentityAlreadyInitialized);
        }
        if app.store().pending_paired_identity()?.is_some()
            || app.store().current_pairing_attempt()?.is_some()
        {
            return Err(DevicePairingError::RecoveryRequired);
        }
        if let Some(invitation) = &invitation {
            let now = wall_time_ms()?;
            if invitation
                .expires_at_ms
                .saturating_add(ALLOWED_CLOCK_SKEW_MS)
                <= now
            {
                return Err(DevicePairingError::InvitationExpired);
            }
            // The code's expiry is the other device's clock plus the code's life. Further ahead
            // than that plus the allowed skew, this device's clock is behind by more than it.
            if invitation.expires_at_ms
                > now
                    .saturating_add(PAIRING_SESSION_CONTROL_TTL_MS)
                    .saturating_add(ALLOWED_CLOCK_SKEW_MS)
            {
                return Err(DevicePairingError::ClockSkew);
            }
        }

        let started = tokio::time::Instant::now();
        let mut entropy = OsEntropy;
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut entropy)?);
        let endpoint_secret = IrohEndpointSecret::generate(&mut entropy)?;
        let secret_bytes = endpoint_secret.to_bytes();
        // D5: home the joining endpoint on the code's relay beside the caller's relays, so a
        // privacy-mode approver never has to dial a relay it did not name.
        let code_relay = invitation
            .as_ref()
            .and_then(|invitation| invitation.relay_urls.as_slice().first())
            .map(|url| url.as_str().to_owned());
        let relays = match &code_relay {
            Some(url) => {
                let parsed = url
                    .parse::<iroh::RelayUrl>()
                    .map_err(|_| DevicePairingError::NetworkNotReady)?;
                match &relays {
                    RelayChoice::Default => RelayChoice::Custom(
                        CustomRelays::parse(&[url.as_str()])
                            .map_err(|_| DevicePairingError::NetworkNotReady)?,
                    )
                    .with_default_relays(),
                    relays => relays.with_relays_after(std::slice::from_ref(&parsed)),
                }
            }
            None => relays,
        };
        let endpoint = EndpointConfig::new(IrohSecretKey::from_bytes(&secret_bytes), mode)
            .relays(relays)
            .bind()
            .await?;
        // The pairing code names the endpoint's addresses; a relay-only endpoint (privacy mode)
        // has none until its home relay connects (chaos run 2026-10-13: every relay-only
        // joiner failed to start pairing). Without one the start fails as `NetworkNotReady`,
        // closing the endpoint, rather than hand out a code no approver could redeem.
        let invitation_relay_trust = match (&invitation, &code_relay) {
            (Some(invitation), Some(url)) => {
                let peer = iroh::EndpointId::from_bytes(invitation.approver_endpoint_id.as_bytes())
                    .map_err(|_| DevicePairingError::NetworkNotReady)?;
                let relay = url
                    .parse::<iroh::RelayUrl>()
                    .map_err(|_| DevicePairingError::NetworkNotReady)?;
                Some(hub_net::trust_relays_for_attempt(
                    endpoint.id(),
                    peer,
                    [relay],
                ))
            }
            _ => None,
        };
        let approver_destination = invitation
            .as_ref()
            .map(|invitation| {
                hub_net::endpoint_addr_from_hints(
                    invitation.approver_endpoint_id,
                    &invitation.direct_addresses,
                    &invitation.relay_urls,
                )
            })
            .transpose()?;
        let prepared = async {
            let address =
                pairing_address(&endpoint, mode, pairing_relay_wait(mode), last_resort).await?;
            let (payload, pairing_code) = match &invitation {
                Some(invitation) => (
                    pairing_invitation_payload(
                        &address,
                        &device,
                        &mut entropy,
                        invitation,
                        code_relay.as_deref(),
                    )?,
                    None,
                ),
                None => {
                    let payload = pairing_payload(&address, &device, &mut entropy)?;
                    let code = Some(Zeroizing::new(encode_pairing_qr(&payload)?));
                    (payload, code)
                }
            };
            Ok::<_, DevicePairingError>((payload, pairing_code))
        }
        .await;
        let (payload, pairing_code) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                endpoint.close().await;
                return Err(error);
            }
        };
        let session_id = payload.offer.session_id;
        let expires_at_ms = payload.offer.expires_at_ms;
        let pinned_approver_endpoint = invitation
            .as_ref()
            .map(|invitation| invitation.approver_endpoint_id);
        let invitation_delivery = approver_destination.map(|approver| InvitationDelivery {
            approver,
            offer: payload.offer.clone(),
        });
        let service = PairingConfirmationService::with_bootstrap_store(
            Arc::clone(&device),
            endpoint_secret,
            OsEntropy,
            SystemPairingClock::new(),
            app.shared_store(),
        )
        .with_mailbox_catalog(
            app.mailbox_catalog()
                .map_err(|error| DevicePairingError::Mailbox(Box::new(error)))?,
        );
        let validation_started = service.subscribe_validation_started();
        let authorization_staged = service.subscribe_authorization_staged();
        let bootstrap_installs = service.subscribe_bootstrap_installs();
        let device_limit_refusals = service.subscribe_device_limit_refusals();
        let comparison_events = service.subscribe_comparison_events();
        let comparison_service = service.clone();
        service.create_local(payload)?;
        if let Some(approver_endpoint_id) = pinned_approver_endpoint {
            service.pin_approver(session_id, approver_endpoint_id)?;
        }
        // The device's own endpoint key serves only pairing until it joins; the router
        // declines the rest as not served now, never refuses them as lacking (D7).
        // UX-2: a forward code gets a short code beside it, through the chosen registry or the
        // operator's pkarr relay over this endpoint; never from a local-only device without a
        // chosen registry. A slow or failed publish leaves the long code alone.
        let short_code = match pairing_code.as_ref() {
            Some(code) => {
                let registry: Option<Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>> =
                    match app.short_codes().chosen_registry() {
                        Some(registry) => Some(registry),
                        None if mode == EndpointMode::LocalOnly => None,
                        None => {
                            hub_net::short_code_registry::PkarrShortCodeRegistry::new(&endpoint)
                                .ok()
                                .map(|registry| {
                                    Arc::new(registry)
                                        as Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>
                                })
                        }
                    };
                match registry {
                    Some(registry) => tokio::time::timeout(
                        crate::PAIRING_SHORT_CODE_PUBLISH_WAIT,
                        crate::publish_pairing_short_code(registry, code.as_str(), expires_at_ms),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok),
                    None => None,
                }
            }
            None => None,
        };
        let router = HubRouterBuilder::new(endpoint)
            .accept_handler(HubProtocol::Pairing, PairingHandler::new(service))?
            .decline_unserved_protocols()
            .spawn()?;

        Ok(Self {
            app,
            device,
            router,
            validation_started,
            authorization_staged,
            bootstrap_installs,
            device_limit_refusals,
            comparison_events,
            early_words: None,
            comparison_service,
            session_id,
            expires_at_ms,
            pairing_code,
            short_code,
            invitation: invitation_delivery,
            _invitation_relay_trust: invitation_relay_trust,
            started,
        })
    }

    /// Test-only: the served comparison service, for a fixture that keeps the words open
    /// without running the attempt's own timers.
    #[cfg(all(test, windows))]
    pub(crate) fn comparison_service_for_test(
        &self,
    ) -> PairingConfirmationService<OsEntropy, SystemPairingClock> {
        self.comparison_service.clone()
    }

    /// Test-only: the offer this attempt hands to the code's approver in X0.
    #[cfg(test)]
    pub(crate) fn invitation_offer_for_test(&self) -> Option<&PairingSessionOffer> {
        self.invitation.as_ref().map(|delivery| &delivery.offer)
    }

    /// Test-only: the person on this device answers explicitly, not through the fixture gate.
    #[cfg(all(test, windows))]
    pub(crate) fn manual_comparison_for_test(&self) {
        self.comparison_service.manual_comparison_for_test();
    }

    /// The live comparison handle; take it before [`Self::complete_until`] moves the attempt.
    #[must_use]
    pub fn comparison(&self) -> PairingComparisonHandle {
        PairingComparisonHandle {
            service: self.comparison_service.clone(),
            session_id: self.session_id,
        }
    }

    /// The `hubpair:` code this attempt shows, or `None` for a join started from a code.
    #[must_use]
    pub fn pairing_code(&self) -> Option<&str> {
        self.pairing_code.as_ref().map(|code| code.as_str())
    }

    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    /// UX-2: the `XXXXX-XXXXX` short code standing for [`Self::pairing_code`], when one was
    /// published.
    #[must_use]
    pub fn short_code(&self) -> Option<String> {
        self.short_code
            .as_ref()
            .map(crate::PublishedPairingShortCode::display)
    }

    #[must_use]
    pub const fn session_id(&self) -> PairingSessionId {
        self.session_id
    }

    pub async fn complete(self) -> Result<DevicePairingReport, DevicePairingError> {
        self.complete_until(pending(), |_| {}).await
    }

    /// Test-only: an approver that confirms the comparison out of band
    /// (`pairing_comparison::confirmed_for_test`) runs no comparison exchange, so this joiner
    /// takes the comparison as confirmed too. Set before the approver connects.
    #[cfg(all(test, windows))]
    pub(crate) fn auto_match_comparisons_for_test(&self) {
        self.comparison_service.auto_match_comparisons_for_test();
    }

    /// Test-only joiner that answers the words as soon as its screen has them.
    #[cfg(all(test, windows))]
    pub(crate) async fn complete_with_match_for_test(
        self,
    ) -> Result<DevicePairingReport, DevicePairingError> {
        let comparison = self.comparison();
        self.complete_until(pending(), move |progress| {
            if matches!(progress, DevicePairingProgress::ComparingWords(_)) {
                let _ = comparison.answer(crate::PairingComparisonDecision::Match);
            }
        })
        .await
    }

    pub async fn complete_until<C, F>(
        mut self,
        cancel: C,
        mut on_progress: F,
    ) -> Result<DevicePairingReport, DevicePairingError>
    where
        C: Future<Output = ()> + Send,
        F: FnMut(DevicePairingProgress) + Send,
    {
        if let Some(code) = self.pairing_code.as_mut() {
            code.zeroize();
        }
        let short_code = self.short_code.take();
        tokio::pin!(cancel);
        let store = self.app.shared_store();
        let session_id = self.session_id;
        let result = tokio::select! {
            biased;
            result = self.complete_inner(&mut on_progress) => match result {
                // The approver refused, or the comparison ended: this attempt ends as a
                // cancelled one does, so the device can show onboarding with a fresh code.
                Err(
                    error @ (DevicePairingError::DeviceLimitReached
                    | DevicePairingError::ComparisonMismatch
                    | DevicePairingError::ComparisonRejected
                    | DevicePairingError::KeystoreUnavailable
                    | DevicePairingError::ComparisonTimedOut
                    | DevicePairingError::InvitationExpired
                    | DevicePairingError::InvitationEnded
                    | DevicePairingError::InvitationUnreachable),
                ) => match store.request_pairing_discard(session_id) {
                    Ok(()) => Err(error),
                    Err(error) => Err(error.into()),
                },
                result => result,
            },
            // Back, pause and shutdown may race proposal staging. Only the store
            // can atomically decide whether this attempt is still unbound.
            () = &mut cancel => match store.discard_unbound_pairing(session_id) {
                Ok(true) => Err(DevicePairingError::Cancelled),
                Ok(false) => match store.current_pairing_attempt() {
                    // Refresh may already have claimed this exact discard.
                    Ok(Some(attempt)) if attempt.session_id == session_id
                        && attempt.discarding && !attempt.authorization_bound =>
                        Err(DevicePairingError::Cancelled),
                    Ok(_) => Err(DevicePairingError::RecoveryRequired),
                    Err(error) => Err(error.into()),
                },
                Err(error) => Err(error.into()),
            },
        };
        let discarded = matches!(
            &result,
            Err(DevicePairingError::Cancelled
                | DevicePairingError::DeviceLimitReached
                | DevicePairingError::ComparisonMismatch
                | DevicePairingError::ComparisonRejected
                | DevicePairingError::KeystoreUnavailable
                | DevicePairingError::ComparisonTimedOut
                | DevicePairingError::InvitationExpired
                | DevicePairingError::InvitationEnded
                | DevicePairingError::InvitationUnreachable)
        );
        // UX-2: the short code is single use; retire it while this endpoint can still write.
        if let Some(short) = short_code {
            let _ = tokio::time::timeout(Duration::from_secs(3), short.retire()).await;
        }
        self.app
            .mailbox_resources
            .close_from(self.router.endpoint().id());
        if self.router.shutdown().await.is_err() && (result.is_ok() || discarded) {
            Err(DevicePairingError::RouterShutdown)
        } else {
            if discarded {
                store.finish_pairing_discard(session_id).await?;
            }
            result
        }
    }

    async fn complete_inner<F>(
        &mut self,
        on_progress: &mut F,
    ) -> Result<DevicePairingReport, DevicePairingError>
    where
        F: FnMut(DevicePairingProgress),
    {
        if let Some(delivery) = self.invitation.take() {
            on_progress(DevicePairingProgress::ReachingApprover);
            self.deliver_invitation_offer(&delivery).await?;
        }
        let control = Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS);
        let authorized = match tokio::time::timeout_at(
            stage_deadline(self.started, self.started, control),
            // A close from the pinned approver during C1 ends the attempt here, instead of
            // waiting out the session control window and failing as a timeout.
            self.wait_for(true, true, true),
        )
        .await
        .map_err(|_| DevicePairingError::Timeout)??
        {
            PairingWait::Bootstrap(installed) => AuthorizedBootstrap::Installed(installed),
            // The approver's validation is bounded by the session control TTL from its start.
            PairingWait::ValidationStarted => {
                self.wait_for_comparison(on_progress).await?;
                match tokio::time::timeout_at(
                    stage_deadline(self.started, tokio::time::Instant::now(), control),
                    self.wait_for_authorization_stage(),
                )
                .await
                .map_err(|_| DevicePairingError::Timeout)??
                {
                    PairingWait::Bootstrap(installed) => AuthorizedBootstrap::Installed(installed),
                    PairingWait::AuthorizationStaged => {
                        Box::pin(self.wait_for_authorized_bootstrap()).await?
                    }
                    PairingWait::ComparisonEnded(reason) => {
                        return Err(comparison_end_error(reason));
                    }
                    PairingWait::DeviceLimitReached => {
                        return Err(DevicePairingError::DeviceLimitReached);
                    }
                    PairingWait::ValidationStarted => {
                        unreachable!("validation wait excludes validation events")
                    }
                }
            }
            PairingWait::AuthorizationStaged => {
                Box::pin(self.wait_for_authorized_bootstrap()).await?
            }
            PairingWait::ComparisonEnded(reason) => return Err(comparison_end_error(reason)),
            PairingWait::DeviceLimitReached => return Err(DevicePairingError::DeviceLimitReached),
        };
        let installed = match authorized {
            AuthorizedBootstrap::Installed(installed) => *installed,
            // The recovery's own catch-up and adoption finish the same session.
            AuthorizedBootstrap::Recovered(recovery) => {
                return recovery
                    .complete_inner(on_progress)
                    .await
                    .map_err(|error| DevicePairingError::Recovery(Box::new(error)));
            }
        };
        let mut entropy = OsEntropy;
        on_progress(DevicePairingProgress::CatchingUp);

        let destination = endpoint_addr_from_device_route(
            installed.transcript.challenge.approver_endpoint_id,
            installed.transcript.challenge.approver_route.as_ref(),
        )?;
        let local_authority = installed.authority;
        let fetched = match self
            .app
            .device_catalog()
            .fetch_with_authority(
                self.router.endpoint(),
                destination.clone(),
                &self.device,
                &local_authority,
                installed.transcript.challenge.approver_device_id,
                installed.transcript.challenge.approver_device_generation,
                None,
                &mut entropy,
            )
            .await
        {
            Ok(fetched) => fetched,
            // The approver's governance moved on after it froze this bootstrap -- another
            // pairing, a removal -- so it declines a catalog request under the installed
            // manifest. Recovery adopts an active source's current verified governance and
            // catches up from any active source.
            Err(error) if error.source_declined() => {
                tracing::debug!(%error, "pairing: the approver declined catch-up; recovering");
                let recovery = PendingPairingRecovery::for_running_attempt(
                    Arc::clone(&self.app),
                    Arc::clone(&self.device),
                    self.router.endpoint().clone(),
                    self.session_id,
                )
                .map_err(|error| DevicePairingError::Recovery(Box::new(error)))?;
                return recovery
                    .complete_inner(on_progress)
                    .await
                    .map_err(|error| DevicePairingError::Recovery(Box::new(error)));
            }
            Err(error) => return Err(DevicePairingError::DeviceCatalog(Box::new(error))),
        };
        let catch_up = self
            .app
            .pairing_catch_up()
            .complete_with_authority(
                self.session_id,
                self.router.endpoint(),
                destination,
                &self.device,
                &local_authority,
                &fetched,
                &mut entropy,
            )
            .await?;
        on_progress(DevicePairingProgress::Installing);
        admit_pending_pairing_routes(
            &self.app,
            &local_authority,
            &installed.transcript,
            wall_time_ms()?,
        )?;
        let identity = self.app.store().finalize_paired_identity(self.session_id)?;
        Ok(DevicePairingReport { identity, catch_up })
    }

    /// Waits for the approver's bootstrap and, from a little after the authorization on, asks
    /// for it through pairing recovery (SW-17): the device may be in the account already while
    /// its approver crashed before sending it. Whichever comes first finishes the session.
    async fn wait_for_authorized_bootstrap(
        &mut self,
    ) -> Result<AuthorizedBootstrap, DevicePairingError> {
        let recovery = PendingPairingRecovery::for_running_attempt(
            Arc::clone(&self.app),
            Arc::clone(&self.device),
            self.router.endpoint().clone(),
            self.session_id,
        );
        let asks = ask_for_bootstrap(recovery.ok());
        let deadline = stage_deadline(
            self.started,
            tokio::time::Instant::now(),
            Duration::from_millis(PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS),
        );
        let wait = async {
            tokio::select! {
                biased;
                wait = self.wait_for(false, false, true) => {
                    match wait.map_err(DevicePairingError::BootstrapEvent)? {
                        PairingWait::Bootstrap(installed) => {
                            Ok(AuthorizedBootstrap::Installed(installed))
                        }
                        PairingWait::ComparisonEnded(reason) => {
                            Err(comparison_end_error(reason))
                        }
                        PairingWait::DeviceLimitReached => {
                            Err(DevicePairingError::DeviceLimitReached)
                        }
                        PairingWait::ValidationStarted | PairingWait::AuthorizationStaged => {
                            unreachable!("the bootstrap wait reports installs and refusals only")
                        }
                    }
                }
                recovery = asks => recovery.map(|pending| AuthorizedBootstrap::Recovered(Box::new(pending)))
                    .map_err(|error| DevicePairingError::Recovery(Box::new(error))),
            }
        };
        tokio::time::timeout_at(deadline, wait)
            .await
            .map_err(|_| DevicePairingError::Timeout)?
    }

    /// X0: delivers this attempt's offer to the approver named by the code, retrying until it
    /// answers, a terminal answer arrives, or the delivery window closes.
    async fn deliver_invitation_offer(
        &self,
        delivery: &InvitationDelivery,
    ) -> Result<(), DevicePairingError> {
        let deadline = tokio::time::Instant::now()
            + Duration::from_millis(PAIRING_INVITATION_DELIVERY_WINDOW_MS);
        loop {
            match PairingClient::new()
                .deliver_invitation_offer(
                    self.router.endpoint(),
                    delivery.approver.clone(),
                    &delivery.offer,
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(PairingClientError::InvitationEnded) => {
                    return Err(DevicePairingError::InvitationEnded);
                }
                Err(PairingClientError::Body(_))
                | Err(PairingClientError::Shape(_))
                | Err(PairingClientError::AuthorizationProposalMismatch)
                | Err(PairingClientError::Crypto(_)) => {
                    return Err(DevicePairingError::InvitationEnded);
                }
                Err(_) if tokio::time::Instant::now() >= deadline => {
                    return Err(DevicePairingError::InvitationUnreachable);
                }
                Err(_) => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    }

    /// T49: waits for the comparison words, then for both people and the tag exchange.
    async fn wait_for_comparison<F>(
        &mut self,
        on_progress: &mut F,
    ) -> Result<(), DevicePairingError>
    where
        F: FnMut(DevicePairingProgress),
    {
        #[cfg(test)]
        if self
            .comparison_service
            .auto_match_comparisons_for_test_enabled()
        {
            let deadline = stage_deadline(
                self.started,
                tokio::time::Instant::now(),
                Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS),
            );
            loop {
                if self
                    .comparison_service
                    .comparison_is_auto_confirmed_for_test(self.session_id)
                {
                    return Ok(());
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(DevicePairingError::ComparisonTimedOut);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let control = Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS);
        let deadline = stage_deadline(self.started, self.started, control);
        let early = self.early_words.take();
        let first = async {
            match early {
                Some(words) => Ok(words),
                None => self.comparison_events.recv().await,
            }
        };
        let prompt = match tokio::time::timeout_at(deadline, first).await {
            Err(_) => {
                self.comparison_service
                    .comparison_timed_out(self.session_id);
                return Err(DevicePairingError::ComparisonTimedOut);
            }
            Ok(Err(error)) => return Err(DevicePairingError::BootstrapEvent(error)),
            Ok(Ok(PairingComparisonEvent::Ready(prompt))) => prompt,
            Ok(Ok(PairingComparisonEvent::Ended(reason))) => {
                return Err(comparison_end_error(reason));
            }
            // The words were confirmed before this wait subscribed: there is no person left
            // to ask on this device.
            Ok(Ok(PairingComparisonEvent::Confirmed)) => return Ok(()),
        };
        on_progress(DevicePairingProgress::ComparingWords(prompt));
        let ready_at = tokio::time::Instant::now();
        let deadline = stage_deadline(
            self.started,
            ready_at,
            Duration::from_millis(hub_core::limits::PAIRING_COMPARISON_TTL_MS),
        );
        loop {
            match tokio::time::timeout_at(deadline, self.comparison_events.recv()).await {
                Err(_) => {
                    self.comparison_service
                        .comparison_timed_out(self.session_id);
                    return Err(DevicePairingError::ComparisonTimedOut);
                }
                Ok(Err(error)) => return Err(DevicePairingError::BootstrapEvent(error)),
                Ok(Ok(PairingComparisonEvent::Confirmed)) => {
                    on_progress(DevicePairingProgress::WordsConfirmed);
                    return Ok(());
                }
                Ok(Ok(PairingComparisonEvent::Ended(reason))) => {
                    return Err(comparison_end_error(reason));
                }
                Ok(Ok(PairingComparisonEvent::Ready(_))) => {}
            }
        }
    }

    /// The first event after the words were confirmed: the bootstrap, the authorization staging,
    /// a device-limit refusal, or the approver ending the comparison before authorizing.
    async fn wait_for_authorization_stage(
        &mut self,
    ) -> Result<PairingWait, broadcast::error::RecvError> {
        loop {
            tokio::select! {
                event = self.bootstrap_installs.recv() => {
                    let event = event?;
                    if event.transcript.offer.session_id == self.session_id {
                        return Ok(PairingWait::Bootstrap(Box::new(event)));
                    }
                }
                event = self.authorization_staged.recv() => {
                    if event?.session_id == self.session_id {
                        return Ok(PairingWait::AuthorizationStaged);
                    }
                }
                event = self.device_limit_refusals.recv() => {
                    if event?.session_id == self.session_id {
                        return Ok(PairingWait::DeviceLimitReached);
                    }
                }
                event = self.comparison_events.recv() => {
                    if let PairingComparisonEvent::Ended(reason) = event? {
                        return Ok(PairingWait::ComparisonEnded(reason));
                    }
                }
            }
        }
    }

    /// The first event of this session among the bootstrap install, the approver's device-limit
    /// refusal and, when asked for, the authorization staging, the validation start and the
    /// comparison ending. A comparison-ended close after the words were confirmed means the
    /// approver gave up before authorizing, so the joiner must not wait for a bootstrap.
    async fn wait_for(
        &mut self,
        staged: bool,
        validation: bool,
        comparison: bool,
    ) -> Result<PairingWait, broadcast::error::RecvError> {
        loop {
            tokio::select! {
                event = self.bootstrap_installs.recv() => {
                    let event = event?;
                    if event.transcript.offer.session_id == self.session_id {
                        return Ok(PairingWait::Bootstrap(Box::new(event)));
                    }
                }
                event = self.authorization_staged.recv(), if staged => {
                    if event?.session_id == self.session_id {
                        return Ok(PairingWait::AuthorizationStaged);
                    }
                }
                event = self.validation_started.recv(), if validation => {
                    if event?.session_id == self.session_id {
                        return Ok(PairingWait::ValidationStarted);
                    }
                }
                event = self.device_limit_refusals.recv() => {
                    if event?.session_id == self.session_id {
                        return Ok(PairingWait::DeviceLimitReached);
                    }
                }
                event = self.comparison_events.recv(), if comparison => {
                    match event? {
                        PairingComparisonEvent::Ended(reason) => {
                            return Ok(PairingWait::ComparisonEnded(reason));
                        }
                        // Ready at the same moment as the validation start: the words are
                        // shown once that one was seen.
                        words @ PairingComparisonEvent::Ready(_) => self.early_words = Some(words),
                        PairingComparisonEvent::Confirmed => {}
                    }
                }
            }
        }
    }
}

/// Asks the account for this attempt's bootstrap until one is installed, by this ask or by the
/// approver's own delivery. Without a staged identity to ask with, it never resolves and the
/// wait is the approver's delivery alone.
async fn ask_for_bootstrap(
    recovery: Option<PendingPairingRecovery>,
) -> Result<PendingPairingRecovery, PairingRecoveryError> {
    let Some(mut recovery) = recovery else {
        return pending().await;
    };
    let mut delay = recovery_first_ask(recovery.session_id());
    loop {
        tokio::time::sleep(delay).await;
        delay = RUNNING_RECOVERY_ASK_INTERVAL;
        let asked =
            tokio::time::timeout(RUNNING_RECOVERY_ASK_TIMEOUT, recovery.recover_bootstrap()).await;
        match asked {
            Ok(Ok(())) => {
                recovery.note_recovery_acknowledged();
                tracing::info!(
                    session_id = ?recovery.session_id(),
                    "pairing: the bootstrap the approver did not send came through recovery"
                );
                return Ok(recovery);
            }
            Ok(Err(error @ PairingRecoveryError::Withdrawn)) => return Err(error),
            Ok(Err(error)) => tracing::debug!(%error, "pairing: bootstrap recovery ask failed"),
            Err(_) => tracing::debug!("pairing: bootstrap recovery ask timed out"),
        }
        // The last response can be lost after the install and activation
        // committed on both sides. Continue via verified catch-up.
        if recovery.has_installed_bootstrap() {
            return Ok(recovery);
        }
    }
}

pub(super) fn admit_pending_pairing_routes(
    app: &HubApp,
    authority: &crate::CurrentManifestAuthority,
    transcript: &hub_core::pairing::PairingPreAuthorizationTranscript,
    observed_now_ms: u64,
) -> Result<(), DevicePairingError> {
    let authority = authority
        .governance()
        .authority_snapshot()
        .map_err(crate::ManifestAuthorityError::from)?;
    let pending = app
        .store()
        .pending_paired_identity()?
        .ok_or(DevicePairingError::RecoveryRequired)?;
    for route in [
        pending.initial_route(),
        transcript.challenge.approver_route.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        match app
            .store()
            .device_routes()
            .admit(&authority, route, observed_now_ms)
        {
            Ok(_) => {}
            Err(error) if route_cache_error_is_fatal(&error) => return Err(error.into()),
            Err(_) => {}
        }
    }
    Ok(())
}

fn route_cache_error_is_fatal(error: &DeviceRouteStoreError) -> bool {
    matches!(
        error,
        DeviceRouteStoreError::Store(_)
            | DeviceRouteStoreError::Governance(_)
            | DeviceRouteStoreError::CurrentAuthorityUnavailable
            | DeviceRouteStoreError::Corrupt(_)
    )
}

#[cfg(test)]
mod deadline_tests {
    use super::*;

    /// #4: the stages no longer chain fresh timeouts: however late a stage starts, every wait
    /// ends by the code's lifetime plus the approver's staged-authorization lifetime.
    #[test]
    fn every_stage_ends_by_one_overall_deadline() {
        let started = tokio::time::Instant::now();
        let control = Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS);
        let authorized = Duration::from_millis(PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS);
        let overall = started + control + authorized;
        assert_eq!(stage_deadline(started, started, control), started + control);
        let validating = started + control - Duration::from_secs(1);
        assert_eq!(
            stage_deadline(started, validating, control),
            validating + control
        );
        let staged = validating + control - Duration::from_secs(1);
        assert_eq!(stage_deadline(started, staged, authorized), overall);
        assert_eq!(stage_deadline(started, overall + control, control), overall);
    }
}

#[cfg(test)]
mod route_cache_error_tests {
    use super::*;

    #[test]
    fn optional_route_input_failures_skip_but_corruption_propagates() {
        assert!(!route_cache_error_is_fatal(&DeviceRouteStoreError::Crypto(
            hub_crypto::CryptoError::InvalidSignature
        )));
        assert!(!route_cache_error_is_fatal(
            &DeviceRouteStoreError::RouteExpired { generation: 1 }
        ));
        assert!(!route_cache_error_is_fatal(
            &DeviceRouteStoreError::GovernanceChanged
        ));
        assert!(route_cache_error_is_fatal(&DeviceRouteStoreError::Corrupt(
            "pairing route test"
        )));
    }
}

/// #4: a stage's wait ends `window` after `now`, and never after the attempt's overall bound:
/// the code's lifetime, then the approver's staged-authorization lifetime, from `started`.
fn stage_deadline(
    started: tokio::time::Instant,
    now: tokio::time::Instant,
    window: Duration,
) -> tokio::time::Instant {
    let overall = started
        + Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS)
        + Duration::from_millis(PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS);
    (now + window).min(overall)
}

fn comparison_end_error(reason: PairingComparisonEndReason) -> DevicePairingError {
    match reason {
        PairingComparisonEndReason::LocalMismatch => DevicePairingError::ComparisonMismatch,
        PairingComparisonEndReason::TimedOut => DevicePairingError::ComparisonTimedOut,
        PairingComparisonEndReason::KeystoreUnavailable => DevicePairingError::KeystoreUnavailable,
        PairingComparisonEndReason::Repeated
        | PairingComparisonEndReason::InvalidProof
        | PairingComparisonEndReason::Interrupted
        | PairingComparisonEndReason::PeerRejected => DevicePairingError::ComparisonRejected,
    }
}

enum AuthorizedBootstrap {
    Installed(Box<PairingBootstrapInstalled>),
    /// SW-17: the bootstrap came through pairing recovery, which finishes the session.
    Recovered(Box<PendingPairingRecovery>),
}

enum PairingWait {
    Bootstrap(Box<PairingBootstrapInstalled>),
    ValidationStarted,
    AuthorizationStaged,
    /// T49: the comparison ended after the words were confirmed, before authorization.
    ComparisonEnded(PairingComparisonEndReason),
    /// P-DEVICE-CAP: the approver's account already has its most devices.
    DeviceLimitReached,
}

impl fmt::Debug for PendingDevicePairing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingDevicePairing")
            .field("session_id", &self.session_id)
            .field("device_id", &self.device.device_id())
            .field("endpoint_id", &self.router.endpoint().id())
            .field("pairing_code", &"[REDACTED]")
            .finish()
    }
}

/// The offer a pairing code carries for the endpoint at `addr`, naming at
/// most one of its direct addresses and one relay URL. An address with
/// neither is [`DevicePairingError::NetworkNotReady`], never a code that
/// fails its own shape check.
fn pairing_payload(
    addr: &hub_net::IrohEndpointAddr,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<PairingQrPayload, DevicePairingError> {
    let mut session_id = [0_u8; 16];
    let mut session_secret = [0_u8; 32];
    entropy.fill(&mut session_id)?;
    entropy.fill(&mut session_secret)?;
    if session_id.iter().all(|byte| *byte == 0) || session_secret.iter().all(|byte| *byte == 0) {
        return Err(DevicePairingError::InvalidRandomValue);
    }
    pairing_payload_with(
        addr,
        device,
        entropy,
        PairingMode::QR,
        PairingSessionId::from_bytes(session_id),
        PairingSessionSecret::from_bytes(session_secret),
        None,
    )
}

fn pairing_invitation_payload(
    addr: &hub_net::IrohEndpointAddr,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
    invitation: &PairingInvitation,
    code_relay: Option<&str>,
) -> Result<PairingQrPayload, DevicePairingError> {
    pairing_payload_with(
        addr,
        device,
        entropy,
        PairingMode::INVITATION,
        invitation.session_id,
        PairingSessionSecret::from_bytes(*invitation.session_secret.as_bytes()),
        code_relay,
    )
}

#[allow(clippy::too_many_arguments)]
fn pairing_payload_with(
    addr: &hub_net::IrohEndpointAddr,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
    mode: PairingMode,
    session_id: PairingSessionId,
    session_secret: PairingSessionSecret,
    preferred_relay: Option<&str>,
) -> Result<PairingQrPayload, DevicePairingError> {
    let mut nonce = [0_u8; 32];
    entropy.fill(&mut nonce)?;
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(DevicePairingError::InvalidRandomValue);
    }
    let expires_at_ms = wall_time_ms()?
        .checked_add(PAIRING_SESSION_CONTROL_TTL_MS)
        .ok_or(DevicePairingError::ClockOverflow)?;
    let mut direct = addr
        .ip_addrs()
        .map(|value| value.to_string())
        .collect::<Vec<_>>();
    direct.sort();
    direct.dedup();
    direct.truncate(1);
    let mut relays = addr
        .relay_urls()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    relays.sort();
    relays.dedup();
    relays.truncate(1);
    if let Some(preferred) = preferred_relay
        && relays.iter().any(|relay| relay == preferred)
    {
        relays = vec![preferred.to_owned()];
    }
    if direct.is_empty() && relays.is_empty() {
        return Err(DevicePairingError::NetworkNotReady);
    }

    Ok(PairingQrPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        offer: PairingSessionOffer {
            version: WireVersion::new(),
            mode,
            session_id,
            expires_at_ms,
            initiator_endpoint_id: IrohEndpointId::from_bytes(*addr.id.as_bytes()),
            initiator_device_id: device.device_id(),
            proposed_device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            direct_addresses: PairingDirectAddresses::new(
                direct
                    .into_iter()
                    .map(BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new)
                    .collect::<Result<Vec<_>, _>>()?,
            )?,
            relay_urls: PairingRelayUrls::new(
                relays
                    .into_iter()
                    .map(BoundedString::<RELAY_URL_BYTES>::new)
                    .collect::<Result<Vec<_>, _>>()?,
            )?,
            initiator_nonce: PairingNonce::from_bytes(nonce),
        },
        session_secret,
    })
}

fn wall_time_ms() -> Result<u64, DevicePairingError> {
    crate::pairing_approval::wall_time_ms_or(DevicePairingError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum DevicePairingError {
    /// Explicit local service trust could not be captured for this pairing.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error("local identity is already initialized")]
    IdentityAlreadyInitialized,
    #[error("an interrupted pairing must be recovered before starting a new session")]
    RecoveryRequired,
    #[error("pairing session generated an invalid all-zero random value")]
    InvalidRandomValue,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error("pairing session timed out")]
    Timeout,
    #[error("pairing session was cancelled")]
    Cancelled,
    #[error("the account already has its most devices; remove one there first")]
    DeviceLimitReached,
    #[error("the comparison words did not match")]
    ComparisonMismatch,
    #[error("the comparison was rejected or its proof was invalid")]
    ComparisonRejected,
    /// This device's keystore refused to keep its new keys: none is available, or it is
    /// locked. The words matched; the approver is told the same.
    #[error("this device's keystore is unavailable or locked")]
    KeystoreUnavailable,
    #[error("the comparison words were not confirmed in time")]
    ComparisonTimedOut,
    #[error("the shown pairing code is no longer usable")]
    InvitationEnded,
    #[error("the shown pairing code expired")]
    InvitationExpired,
    #[error("this device's clock is more than the allowed skew away from the other device's")]
    ClockSkew,
    #[error("the device that showed the code could not be reached")]
    InvitationUnreachable,
    #[error("pairing router failed to shut down")]
    RouterShutdown,
    /// The new endpoint has no route a pairing code could name for an
    /// approver to dial: its home relay did not connect in time and it has
    /// no direct address to fall back on. The network may still be coming
    /// up; starting again in a moment can succeed.
    #[error("the network is not ready to carry a pairing code yet")]
    NetworkNotReady,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    PairingCode(#[from] PairingCodeError),
    #[error(transparent)]
    PairingService(#[from] PairingConfirmationServiceError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    DeviceCatalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    CatchUp(#[from] PairingCatchUpError),
    #[error(transparent)]
    EndpointBind(#[from] EndpointBindError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    RouterBuild(#[from] HubRouterBuildError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    DeviceRoute(#[from] DeviceRouteStoreError),
    #[error(transparent)]
    PairingStore(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    BootstrapEvent(#[from] broadcast::error::RecvError),
    /// SW-17: the session finished through pairing recovery, and that failed.
    #[error(transparent)]
    Recovery(Box<PairingRecoveryError>),
}

#[cfg(test)]
mod start_route_tests {
    use hub_core::pairing_code::decode_pairing_qr;
    use hub_net::{CustomRelays, EndpointConfig, IrohEndpointAddr, RelayChoice};

    use super::*;

    /// Relays nothing serves: a loopback port no socket holds right now, so
    /// the endpoint can never connect a home relay on them.
    fn unserved_relays() -> RelayChoice {
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        RelayChoice::Custom(CustomRelays::parse(&[format!("https://127.0.0.1:{port}")]).unwrap())
    }

    #[tokio::test]
    async fn a_joiner_binds_the_custom_relays_with_the_default_ones_beside_them() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let choice = unserved_relays();
        let RelayChoice::Custom(custom) = &choice else {
            unreachable!();
        };
        // An unserved loopback relay, another host than the custom one, stands in for the
        // defaults: no real relay is reached.
        let stand_in: iroh::RelayUrl = "https://localhost:1".parse().unwrap();
        let attended = choice.with_relays_after(std::slice::from_ref(&stand_in));
        // Public mode can name its direct route when the deliberately unserved
        // relay does not connect. Inspect the actual bound endpoint's relay map:
        // the custom relay and every default one (here the stand-ins), which a
        // dead custom relay leaves to home on.
        // No last resort either: nothing outside this machine is reached.
        let pending = EndpointConfig::with_local_test_network(
            None,
            PendingDevicePairing::start_on(
                app,
                EndpointMode::Public,
                attended,
                &iroh::RelayMap::empty(),
            ),
        )
        .await
        .unwrap();
        let endpoint = pending.router.endpoint();
        assert!(endpoint.remove_relay(&custom.urls()[0]).await.is_some());
        assert!(endpoint.remove_relay(&stand_in).await.is_some());
        for url in hub_net::default_relay_map().urls::<Vec<_>>() {
            assert!(endpoint.remove_relay(&url).await.is_none());
        }
        assert!(matches!(
            pending.complete_until(std::future::ready(()), |_| {}).await,
            Err(DevicePairingError::Cancelled)
        ));
    }

    /// Swarm chaos run 2026-10-14: a relay-only joiner whose home relay does
    /// not connect within its wait gets `NetworkNotReady`, not a code that
    /// fails its own shape check as an invalid payload.
    #[tokio::test]
    async fn a_relay_only_endpoint_without_a_home_relay_is_not_ready_for_a_code() {
        let endpoint = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[0x5a; 32]),
            EndpointMode::RelayOnly,
        )
        .relays(unserved_relays())
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
        let address = pairing_address(
            &endpoint,
            EndpointMode::RelayOnly,
            Duration::from_millis(200),
            &iroh::RelayMap::empty(),
        )
        .await;
        assert!(matches!(address, Err(DevicePairingError::NetworkNotReady)));
        endpoint.close().await;
    }

    /// R7-4 (decision 2026-10-30): a privacy-mode pairing endpoint whose relays do not
    /// answer never takes n0's relays of last resort: it is not ready for a code, and none
    /// of them joined its map.
    #[tokio::test]
    async fn a_privacy_pairing_endpoint_never_takes_n0s_relays() {
        let endpoint = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[0x6a; 32]),
            EndpointMode::RelayOnly,
        )
        .relays(unserved_relays())
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
        let last_resort = hub_net::last_resort_relay_map();
        let address = pairing_address(
            &endpoint,
            EndpointMode::RelayOnly,
            Duration::from_millis(200),
            &last_resort,
        )
        .await;
        assert!(matches!(address, Err(DevicePairingError::NetworkNotReady)));
        for url in last_resort.urls::<Vec<_>>() {
            assert!(endpoint.remove_relay(&url).await.is_none(), "{url}");
        }
        endpoint.close().await;
    }

    /// A privacy-mode pairing code names no IP address: the address it is built from
    /// (`pairing_address`, [`hub_net::shareable_addr`]) has its relay alone, so a device
    /// without a relay yet makes no code at all rather than one naming its LAN address.
    #[tokio::test]
    async fn a_privacy_pairing_code_names_no_ip_address() {
        let endpoint = crate::privacy_test_endpoint::privacy_lan_endpoint(0x7c).await;
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        // The endpoint's full address would make a code naming its LAN address.
        assert!(pairing_payload(&endpoint.addr(), &device, &mut OsEntropy).is_ok());
        let shared = hub_net::shareable_addr(&endpoint);
        assert_eq!(shared.ip_addrs().count(), 0);
        assert!(matches!(
            pairing_payload(&shared, &device, &mut OsEntropy),
            Err(DevicePairingError::NetworkNotReady)
        ));
        endpoint.close().await;
    }

    /// A pairing code names a route or is not built: an address with neither
    /// a direct address nor a relay URL is `NetworkNotReady`, and one with a
    /// relay URL makes a code that decodes back to the same offer.
    #[test]
    fn a_pairing_code_names_a_route_or_is_not_built() {
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let bare = IrohEndpointAddr::new(IrohSecretKey::from_bytes(&[0x5b; 32]).public());
        assert!(matches!(
            pairing_payload(&bare, &device, &mut OsEntropy),
            Err(DevicePairingError::NetworkNotReady)
        ));

        let relay = "https://relay.example.org"
            .parse::<iroh::RelayUrl>()
            .unwrap();
        let payload =
            pairing_payload(&bare.with_relay_url(relay), &device, &mut OsEntropy).unwrap();
        let code = encode_pairing_qr(&payload).unwrap();
        assert!(decode_pairing_qr(&code).unwrap() == payload);
    }

    #[tokio::test]
    async fn joiner_from_a_clearly_stale_code_fails_as_expired() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let invitation = PairingInvitation {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id: PairingSessionId::from_bytes([9; 16]),
            expires_at_ms: 1,
            approver_endpoint_id: IrohEndpointId::from_bytes([0x51; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4046".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            session_secret: PairingSessionSecret::from_bytes([0x52; 32]),
            ext: Default::default(),
        };
        assert!(matches!(
            PendingDevicePairing::start_from_invitation(
                app,
                EndpointMode::LocalOnly,
                &RelayChoice::Default,
                invitation,
            )
            .await,
            Err(DevicePairingError::InvitationExpired)
        ));
    }

    /// UX-3: a code whose expiry lies further ahead than its life plus the allowed skew means
    /// this device's clock is behind; the join says so before it starts any network work.
    #[tokio::test]
    async fn joiner_far_behind_the_codes_clock_fails_as_clock_skew() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let invitation = PairingInvitation {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id: PairingSessionId::from_bytes([9; 16]),
            expires_at_ms: wall_time_ms().unwrap()
                + PAIRING_SESSION_CONTROL_TTL_MS
                + ALLOWED_CLOCK_SKEW_MS
                + 60_000,
            approver_endpoint_id: IrohEndpointId::from_bytes([0x51; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4046".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
            session_secret: PairingSessionSecret::from_bytes([0x52; 32]),
            ext: Default::default(),
        };
        assert!(matches!(
            PendingDevicePairing::start_from_invitation(
                app,
                EndpointMode::LocalOnly,
                &RelayChoice::Default,
                invitation,
            )
            .await,
            Err(DevicePairingError::ClockSkew)
        ));
    }
}
