use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use hub_core::{
    bounded::LimitError,
    ids::{AccountId, PairingSessionId},
    limits::PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, RelayUrls,
    },
    pairing::{
        PairingAuthorizationProposal, PairingAuthorizationRequest, PairingConfirmation,
        PairingPreAuthorizationTranscript, PairingQrPayload, PairingSessionSecret,
    },
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropySource, IrohEndpointSecret, OsEntropy,
    PairingExporterSecret, VaultError, VaultRecord, VaultRecordKind,
};
use hub_net::{
    AuthenticatedTransportPeer, IrohSecretKey, PairingResponseDelivery, PairingService,
    PairingServiceError, PreparedPairingResponse,
};
use hub_store::{PairedIdentity, Store, StoreError, VaultAccessError, VaultKey};
use tokio::sync::{broadcast, watch};

use crate::pairing_admission::{validate_pairing_claim_offer, verify_pairing_approver_proof};
use crate::pairing_confirmation::complete_pairing_confirmation;
use crate::pairing_confirmation::prepare_verified_pairing_confirmation;
use crate::{
    AuthenticatedPairingClaim, MAX_ACTIVE_PAIRING_SESSIONS, PairingClaimReservation,
    PairingConfirmationError, PairingSessionRegistry, PairingSessionRegistryError,
    PreparedPairingClaim, abort_pairing_confirmation,
};

const MAX_AUTHENTICATED_HANDOFFS: usize = MAX_ACTIVE_PAIRING_SESSIONS;
const AUTHORIZATION_STAGE_EVENT_CAPACITY: usize = MAX_ACTIVE_PAIRING_SESSIONS;
const VALIDATION_STAGE_EVENT_CAPACITY: usize = MAX_ACTIVE_PAIRING_SESSIONS;
const BOOTSTRAP_INSTALL_EVENT_CAPACITY: usize = MAX_ACTIVE_PAIRING_SESSIONS;
const DEVICE_LIMIT_EVENT_CAPACITY: usize = MAX_ACTIVE_PAIRING_SESSIONS;

#[derive(Clone, PartialEq, Eq)]
pub struct PairingBootstrapInstalled {
    pub account_id: AccountId,
    pub transcript: PairingPreAuthorizationTranscript,
    pub authority: crate::CurrentManifestAuthority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingAuthorizationStaged {
    pub session_id: PairingSessionId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingValidationStarted {
    pub session_id: PairingSessionId,
}

/// P-DEVICE-CAP: the session's approver refused it, its account already having its most devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingDeviceLimitReached {
    pub session_id: PairingSessionId,
}

/// T49 joiner-side comparison progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairingComparisonEvent {
    Ready(crate::PairingComparisonPrompt),
    Confirmed,
    Ended(PairingComparisonEndReason),
}

/// Why the joiner ended the comparison, and with it the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingComparisonEndReason {
    Repeated,
    InvalidProof,
    Interrupted,
    LocalMismatch,
    PeerRejected,
    TimedOut,
    /// This device's keystore refused to keep its new keys (none, or locked).
    KeystoreUnavailable,
}

enum ComparisonState {
    Awaiting,
    Offered {
        commit: hub_core::pairing::PairingComparisonCommit,
        initiator_nonce: hub_core::wire::PairingNonce,
        exporter: PairingExporterSecret,
    },
    Ready {
        secret: hub_crypto::pairing::PairingComparisonSecret,
        prompt: crate::PairingComparisonPrompt,
        local: Option<crate::PairingComparisonDecision>,
    },
    Confirmed {
        secret: hub_crypto::pairing::PairingComparisonSecret,
    },
    /// Test fixtures that never run X1 and are not about the comparison gate.
    #[cfg(test)]
    AutoConfirmed,
}

impl ComparisonState {
    fn is_confirmed(&self) -> bool {
        match self {
            Self::Confirmed { .. } => true,
            #[cfg(test)]
            Self::AutoConfirmed => true,
            _ => false,
        }
    }
}

impl fmt::Debug for PairingBootstrapInstalled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingBootstrapInstalled")
            .field("account_id", &self.account_id)
            .field("session_id", &self.transcript.offer.session_id)
            .field(
                "approver_endpoint_id",
                &self.transcript.challenge.approver_endpoint_id,
            )
            .field(
                "approver_device_id",
                &self.transcript.challenge.approver_device_id,
            )
            .field(
                "approver_device_generation",
                &self.transcript.challenge.approver_device_generation,
            )
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingNow {
    wall_ms: u64,
    monotonic_ms: u64,
}

impl PairingNow {
    #[must_use]
    pub const fn new(wall_ms: u64, monotonic_ms: u64) -> Self {
        Self {
            wall_ms,
            monotonic_ms,
        }
    }

    #[must_use]
    pub const fn wall_ms(self) -> u64 {
        self.wall_ms
    }

    #[must_use]
    pub const fn monotonic_ms(self) -> u64 {
        self.monotonic_ms
    }
}

pub trait PairingClock: Send + Sync + 'static {
    fn now(&self) -> PairingNow;
}

/// The wall time is read on every call: a service that lives as long as the network runs would
/// otherwise fall behind by every sleep, since `Instant` stands still while most systems are
/// suspended, and refuse a fresh code as clock skew. It is the clock the codes are written with
/// (`hub_core::time`): against the raw one, a system clock set back a little below the time floor
/// would refuse every code this device makes as living too long.
#[derive(Clone, Debug)]
pub struct SystemPairingClock {
    started_at: Instant,
}

impl SystemPairingClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
        }
    }
}

impl Default for SystemPairingClock {
    fn default() -> Self {
        Self::new()
    }
}

impl PairingClock for SystemPairingClock {
    fn now(&self) -> PairingNow {
        PairingNow::new(
            hub_core::time::unix_now_ms_saturating(),
            duration_ms(self.started_at.elapsed()),
        )
    }
}

pub struct PendingPairingClaim {
    session_id: PairingSessionId,
    prepared: PreparedPairingClaim,
    verified_approver_manifest: hub_core::manifest::DeviceManifest,
}

#[derive(Clone, Copy)]
pub struct ReservedPairingClaim {
    session_id: PairingSessionId,
    claim_token: crate::PairingClaimToken,
}

struct ReservedClaimGuard<'a, E: EntropySource, C: PairingClock> {
    service: &'a PairingConfirmationService<E, C>,
    reserved: Option<ReservedPairingClaim>,
}

impl<'a, E: EntropySource, C: PairingClock> ReservedClaimGuard<'a, E, C> {
    fn new(service: &'a PairingConfirmationService<E, C>, reserved: ReservedPairingClaim) -> Self {
        Self {
            service,
            reserved: Some(reserved),
        }
    }

    fn take(&mut self) -> ReservedPairingClaim {
        self.reserved
            .take()
            .expect("pairing reservation guard is consumed once")
    }
}

impl<E: EntropySource, C: PairingClock> Drop for ReservedClaimGuard<'_, E, C> {
    fn drop(&mut self) {
        if let Some(reserved) = self.reserved.take() {
            self.service.fail_reserved(reserved);
        }
    }
}

impl fmt::Debug for PendingPairingClaim {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingPairingClaim")
            .field("session_id", &self.session_id)
            .field("prepared", &"[REDACTED]")
            .finish()
    }
}

struct PairingServiceState<E> {
    registry: PairingSessionRegistry,
    entropy: E,
    pending_handoffs: BTreeSet<PairingSessionId>,
    authenticated: BTreeMap<PairingSessionId, AuthenticatedPairingHandoff>,
    bootstrapping: BTreeSet<PairingSessionId>,
    installed_bootstraps: BTreeMap<PairingSessionId, AuthenticatedPairingHandoff>,
}

struct AuthenticatedPairingHandoff {
    claim: AuthenticatedPairingClaim,
    session_secret: PairingSessionSecret,
    verified_approver_manifest: hub_core::manifest::DeviceManifest,
    bootstrap_install_event_pending: bool,
    comparison: ComparisonState,
    comparison_watch: watch::Sender<Option<crate::PairingComparisonDecision>>,
}

pub struct PairingConfirmationService<E, C> {
    initiator: Arc<DeviceKeyBundle>,
    bootstrap_store: Option<Arc<Store>>,
    endpoint_secret: Option<Arc<IrohEndpointSecret>>,
    mailbox_catalog: Arc<hub_net::mailbox_catalog::MailboxCatalog>,
    validation_started: broadcast::Sender<PairingValidationStarted>,
    authorization_staged: broadcast::Sender<PairingAuthorizationStaged>,
    bootstrap_installs: broadcast::Sender<PairingBootstrapInstalled>,
    device_limit_refusals: broadcast::Sender<PairingDeviceLimitReached>,
    comparison_events: broadcast::Sender<PairingComparisonEvent>,
    #[cfg(test)]
    auto_match_comparison: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    answer_wrong_comparison_tag: Arc<std::sync::atomic::AtomicBool>,
    state: Arc<Mutex<PairingServiceState<E>>>,
    clock: Arc<C>,
}

impl<E, C> Clone for PairingConfirmationService<E, C> {
    fn clone(&self) -> Self {
        Self {
            initiator: Arc::clone(&self.initiator),
            bootstrap_store: self.bootstrap_store.as_ref().map(Arc::clone),
            endpoint_secret: self.endpoint_secret.as_ref().map(Arc::clone),
            mailbox_catalog: Arc::clone(&self.mailbox_catalog),
            validation_started: self.validation_started.clone(),
            authorization_staged: self.authorization_staged.clone(),
            bootstrap_installs: self.bootstrap_installs.clone(),
            device_limit_refusals: self.device_limit_refusals.clone(),
            comparison_events: self.comparison_events.clone(),
            #[cfg(test)]
            auto_match_comparison: Arc::clone(&self.auto_match_comparison),
            #[cfg(test)]
            answer_wrong_comparison_tag: Arc::clone(&self.answer_wrong_comparison_tag),
            state: Arc::clone(&self.state),
            clock: Arc::clone(&self.clock),
        }
    }
}

impl<E, C> PairingConfirmationService<E, C> {
    #[must_use]
    pub fn new(initiator: Arc<DeviceKeyBundle>, entropy: E, clock: C) -> Self {
        let (validation_started, _) = broadcast::channel(VALIDATION_STAGE_EVENT_CAPACITY);
        let (authorization_staged, _) = broadcast::channel(AUTHORIZATION_STAGE_EVENT_CAPACITY);
        let (bootstrap_installs, _) = broadcast::channel(BOOTSTRAP_INSTALL_EVENT_CAPACITY);
        let (device_limit_refusals, _) = broadcast::channel(DEVICE_LIMIT_EVENT_CAPACITY);
        let (comparison_events, _) = broadcast::channel(VALIDATION_STAGE_EVENT_CAPACITY);
        Self {
            initiator,
            bootstrap_store: None,
            endpoint_secret: None,
            mailbox_catalog: Arc::new(hub_net::mailbox_catalog::MailboxCatalog::default()),
            validation_started,
            authorization_staged,
            bootstrap_installs,
            device_limit_refusals,
            comparison_events,
            #[cfg(test)]
            // Tests exercise the production comparison answer path unless they opt in.
            auto_match_comparison: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            answer_wrong_comparison_tag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            state: Arc::new(Mutex::new(PairingServiceState {
                registry: PairingSessionRegistry::new(),
                entropy,
                pending_handoffs: BTreeSet::new(),
                authenticated: BTreeMap::new(),
                bootstrapping: BTreeSet::new(),
                installed_bootstraps: BTreeMap::new(),
            })),
            clock: Arc::new(clock),
        }
    }

    #[must_use]
    pub fn with_bootstrap_store(
        initiator: Arc<DeviceKeyBundle>,
        endpoint_secret: IrohEndpointSecret,
        entropy: E,
        clock: C,
        store: Arc<Store>,
    ) -> Self {
        let mut service = Self::new(initiator, entropy, clock);
        service.bootstrap_store = Some(store);
        service.endpoint_secret = Some(Arc::new(endpoint_secret));
        service
    }

    /// Uses an immutable explicitly configured catalog to verify installed seed rosters.
    /// Carried bootstrap introductions never extend this trust boundary.
    #[must_use]
    pub fn with_mailbox_catalog(
        mut self,
        catalog: Arc<hub_net::mailbox_catalog::MailboxCatalog>,
    ) -> Self {
        self.mailbox_catalog = catalog;
        self
    }

    #[must_use]
    pub fn subscribe_bootstrap_installs(&self) -> broadcast::Receiver<PairingBootstrapInstalled> {
        self.bootstrap_installs.subscribe()
    }

    #[must_use]
    pub fn subscribe_authorization_staged(
        &self,
    ) -> broadcast::Receiver<PairingAuthorizationStaged> {
        self.authorization_staged.subscribe()
    }

    #[must_use]
    pub fn subscribe_validation_started(&self) -> broadcast::Receiver<PairingValidationStarted> {
        self.validation_started.subscribe()
    }

    #[must_use]
    pub fn subscribe_device_limit_refusals(
        &self,
    ) -> broadcast::Receiver<PairingDeviceLimitReached> {
        self.device_limit_refusals.subscribe()
    }

    #[must_use]
    pub fn subscribe_comparison_events(&self) -> broadcast::Receiver<PairingComparisonEvent> {
        self.comparison_events.subscribe()
    }

    /// #79: a join from a `hubjoin:` code accepts C1..C3 only from the code's approver.
    pub fn pin_approver(
        &self,
        session_id: PairingSessionId,
        approver_endpoint_id: hub_core::ids::IrohEndpointId,
    ) -> Result<(), PairingConfirmationServiceError> {
        let mut state = self.lock_state()?;
        state
            .registry
            .pin_approver(session_id, approver_endpoint_id)
            .map_err(PairingConfirmationServiceError::Registry)
    }

    pub fn create_local(
        &self,
        payload: PairingQrPayload,
    ) -> Result<(), PairingConfirmationServiceError>
    where
        C: PairingClock,
    {
        if payload.offer.initiator_device_id != self.initiator.device_id()
            || payload.offer.proposed_device_generation != self.initiator.generation()
            || payload.offer.signing_public_key != self.initiator.signing_key().public_key()
            || payload.offer.encryption_public_key != self.initiator.encryption_key().public_key()
        {
            return Err(PairingConfirmationServiceError::InitiatorKeyMismatch);
        }
        let now = self.clock.now();
        let mut state = self.lock_state()?;
        if let Some(store) = &self.bootstrap_store {
            store.begin_pairing_attempt(payload.offer.session_id)?;
        }
        prune_authenticated(&mut state.authenticated, now.monotonic_ms());
        prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
        state
            .registry
            .create_local(payload, now.wall_ms(), now.monotonic_ms())?;
        Ok(())
    }

    pub fn authenticated_claim(
        &self,
        session_id: PairingSessionId,
    ) -> Result<Option<AuthenticatedPairingClaim>, PairingConfirmationServiceError>
    where
        C: PairingClock,
    {
        let now = self.clock.now();
        let mut state = self.lock_state()?;
        prune_authenticated(&mut state.authenticated, now.monotonic_ms());
        prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
        Ok(state
            .authenticated
            .get(&session_id)
            .map(|handoff| handoff.claim.clone()))
    }

    pub async fn authorization_proposal(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &PairingAuthorizationRequest,
    ) -> Result<PairingAuthorizationProposal, PairingConfirmationServiceError>
    where
        C: PairingClock,
    {
        #[cfg(test)]
        record_authorization_proposal_for_test(request.session_id);
        let now = self.clock.now();
        let (authenticated, verified_approver_manifest) = {
            let mut state = self.lock_state()?;
            let Some(handoff) = state.authenticated.get_mut(&request.session_id) else {
                return Err(PairingConfirmationServiceError::MissingAuthenticatedHandoff);
            };
            if !handoff.comparison.is_confirmed() {
                return Err(PairingConfirmationServiceError::ComparisonNotConfirmed);
            }
            if handoff.claim.is_expired(now.monotonic_ms()) {
                state.authenticated.remove(&request.session_id);
                return Err(PairingConfirmationServiceError::ExpiredAuthenticatedHandoff);
            }
            if handoff.claim.transcript().challenge.approver_endpoint_id != peer.endpoint_id() {
                return Err(PairingConfirmationServiceError::AuthenticatedPeerMismatch);
            }
            request
                .validate_for_transcript(handoff.claim.transcript())
                .map_err(|_| PairingConfirmationServiceError::AuthorizationRequestMismatch)?;
            (
                handoff.claim.clone(),
                handoff.verified_approver_manifest.clone(),
            )
        };
        if let Some(store) = self.bootstrap_store.as_ref()
            && let Some(pending) = store.pending_paired_identity()?
        {
            if pending.transcript() != authenticated.transcript()
                || pending.verified_approver_manifest() != Some(&verified_approver_manifest)
            {
                return Err(PairingConfirmationServiceError::IdentityStagingConflict);
            }
            return Ok(pending.proposal().clone());
        }
        let initial_route =
            pairing_initial_route(&self.initiator, authenticated.transcript(), now.wall_ms())?;
        let proposal = crate::mailbox::pairing::authorization_proposal_for_targets(
            &self.initiator,
            authenticated.transcript(),
            Some(initial_route),
        )
        .map_err(PairingConfirmationServiceError::Crypto)?;
        let staged = self
            .stage_authorization_identity(
                authenticated.transcript(),
                &proposal,
                &verified_approver_manifest,
            )
            .await?;
        if staged && self.renew_authenticated_for_bootstrap(&authenticated)? {
            let _ = self.authorization_staged.send(PairingAuthorizationStaged {
                session_id: request.session_id,
            });
        }
        Ok(proposal)
    }

    async fn stage_authorization_identity(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        proposal: &PairingAuthorizationProposal,
        verified_approver_manifest: &hub_core::manifest::DeviceManifest,
    ) -> Result<bool, PairingConfirmationServiceError> {
        let Some(store) = self.bootstrap_store.as_ref() else {
            return Ok(false);
        };
        let endpoint_secret = self
            .endpoint_secret
            .as_ref()
            .ok_or(PairingConfirmationServiceError::IdentityStagingDisabled)?;

        let expected_endpoint_id = hub_core::ids::IrohEndpointId::from_bytes(
            *IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
                .public()
                .as_bytes(),
        );
        if expected_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id {
            return Err(PairingConfirmationServiceError::IdentityStagingConflict);
        }

        // Only reached with nothing staged (the caller answers a staged identity itself): a
        // binding left from before failed its staging, which no later proposal can finish.
        if store
            .bound_pairing_identity(transcript.offer.session_id)?
            .is_some()
        {
            tracing::debug!("pairing: an earlier staging of this attempt failed after its bind");
            return Err(PairingConfirmationServiceError::IdentityStagingConflict);
        }
        let prepared = VaultRecord::prepare_device_platform_user_async(
            proposal.requested_account_id,
            &self.initiator,
            endpoint_secret,
            &mut OsEntropy,
        )
        .await?;
        let identity = PairedIdentity::new_with_verified_approver_manifest(
            prepared.record().clone(),
            transcript.clone(),
            proposal.clone(),
            verified_approver_manifest.clone(),
        )?;
        // #5: bind, publish and stage run as one task, so a caller cancelled in between (the
        // handler's timeout) cannot leave the attempt bound but unstaged; a later proposal then
        // finds the staged identity.
        let (staging_store, session_id) = (Arc::clone(store), transcript.offer.session_id);
        let staging = tokio::spawn(async move {
            staging_store.bind_pairing_attempt(&identity)?;
            let permit = staging_store.begin_pairing_publication(session_id)?;
            let published = prepared.publish().await?;
            drop(permit);
            // The durable binding owns cleanup even if staging fails.
            let _record = published.commit();
            staging_store.stage_paired_identity(&identity)?;
            Ok::<(), PairingConfirmationServiceError>(())
        });
        staging.await.map_err(|error| {
            tracing::debug!(?error, "pairing: the identity staging task failed");
            PairingConfirmationServiceError::IdentityStagingConflict
        })??;

        let pending = store
            .pending_paired_identity()?
            .ok_or(PairingConfirmationServiceError::IdentityStagingConflict)?;
        if !pending.matches_authorization(transcript, proposal)
            || pending.verified_approver_manifest() != Some(verified_approver_manifest)
        {
            return Err(PairingConfirmationServiceError::IdentityStagingConflict);
        }
        let vault = store
            .vault()
            .unlock_device_platform_user(VaultKey::new(
                proposal.requested_account_id,
                VaultRecordKind::Device,
            ))
            .await?;
        let device = vault.device();
        let reopened_endpoint_id = hub_core::ids::IrohEndpointId::from_bytes(
            *IrohSecretKey::from_bytes(&vault.iroh_endpoint_secret().to_bytes())
                .public()
                .as_bytes(),
        );
        if device.device_id() != proposal.initiator_device_id
            || device.generation() != proposal.proposed_device_generation
            || device.signing_key().public_key() != proposal.signing_public_key
            || device.encryption_key().public_key() != proposal.encryption_public_key
            || vault.iroh_endpoint_secret().to_bytes() != endpoint_secret.to_bytes()
            || reopened_endpoint_id != expected_endpoint_id
        {
            vault.lock();
            return Err(PairingConfirmationServiceError::IdentityStagingConflict);
        }
        vault.lock();
        Ok(true)
    }

    fn renew_authenticated_for_bootstrap(
        &self,
        authenticated: &AuthenticatedPairingClaim,
    ) -> Result<bool, PairingConfirmationServiceError>
    where
        C: PairingClock,
    {
        let now = self.clock.now();
        let session_id = authenticated.transcript().offer.session_id;
        let mut state = self.lock_state()?;
        let Some(handoff) = state.authenticated.get_mut(&session_id) else {
            return Err(PairingConfirmationServiceError::MissingAuthenticatedHandoff);
        };
        if !handoff.claim.matches_claim(authenticated) {
            return Err(PairingConfirmationServiceError::MissingAuthenticatedHandoff);
        }
        if handoff.claim.is_expired(now.monotonic_ms()) {
            state.authenticated.remove(&session_id);
            return Err(PairingConfirmationServiceError::ExpiredAuthenticatedHandoff);
        }
        Ok(handoff.claim.renew_for_bootstrap_stage(now.monotonic_ms()))
    }

    fn lock_state(
        &self,
    ) -> Result<MutexGuard<'_, PairingServiceState<E>>, PairingConfirmationServiceError> {
        self.state
            .lock()
            .map_err(|_| PairingConfirmationServiceError::Unavailable)
    }
}

impl<E, C> fmt::Debug for PairingConfirmationService<E, C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingConfirmationService")
            .field("initiator_device_id", &self.initiator.device_id())
            .field("bootstrap_enabled", &self.bootstrap_store.is_some())
            .field("state", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl<E, C> PairingService for PairingConfirmationService<E, C>
where
    E: EntropySource + Send + 'static,
    C: PairingClock,
{
    type Pending = PendingPairingClaim;
    type PreAuthorizationAdmission = ReservedPairingClaim;
    type ComparisonPending = PairingSessionId;

    async fn admit_pre_authorization(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self::PreAuthorizationAdmission, PairingServiceError> {
        self.reserve_for_prepare(peer, transcript)
            .map_err(|error| match error {
                // The session id is terminally consumed: this approver is not the one that
                // finished it, but the code it holds is spent either way.
                PairingConfirmationServiceError::Registry(
                    PairingSessionRegistryError::TerminalReplay,
                ) => PairingServiceError::SessionFinished,
                error => rejected("admit")(error),
            })
    }

    fn abort_pre_authorization(&self, admission: Self::PreAuthorizationAdmission) {
        self.fail_reserved(admission);
    }

    async fn prepare(
        &self,
        admission: Self::PreAuthorizationAdmission,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        authority_pages: Vec<hub_core::manifest_authority::ManifestAuthorityPage>,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: PairingConfirmation,
    ) -> Result<PreparedPairingResponse<Self::Pending>, PairingServiceError> {
        let mut reserved = ReservedClaimGuard::new(self, admission);
        let _ = self.validation_started.send(PairingValidationStarted {
            session_id: transcript.offer.session_id,
        });
        let proof_transcript = transcript.clone();
        let verified = match tokio::task::spawn_blocking(move || {
            verify_pairing_approver_proof(&proof_transcript, &authority_pages, peer)
        })
        .await
        {
            Ok(result) => result,
            Err(error) => return Err(rejected("verify task")(error)),
        };
        let verified = match verified {
            Ok(verified) => verified,
            Err(error) => {
                self.record_failed_reserved(reserved.take());
                return Err(rejected("verify")(error));
            }
        };
        let reserved = reserved.take();
        let (confirmation, pending) = self
            .finish_verified_prepare(
                reserved,
                verified,
                transcript,
                exporter_secret,
                approver_confirmation,
            )
            .map_err(rejected("prepare"))?;
        Ok(PreparedPairingResponse::new(confirmation, pending))
    }

    fn finalize(
        &self,
        pending: Self::Pending,
        delivery: PairingResponseDelivery,
    ) -> Result<(), PairingServiceError> {
        self.finalize_locked(pending, delivery)
            .map_err(rejected("finalize"))
    }

    async fn authorization_proposal(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PairingAuthorizationRequest,
    ) -> Result<PairingAuthorizationProposal, PairingServiceError> {
        let session_id = request.session_id;
        PairingConfirmationService::authorization_proposal(self, peer, &request)
            .await
            .map_err(|error| match error {
                // Cross-machine swarm: a keystore that refuses the new device's keys is no
                // rejection of the words; both sides are told what it is.
                PairingConfirmationServiceError::Vault(_)
                | PairingConfirmationServiceError::VaultAccess(_) => {
                    tracing::warn!(
                        ?error,
                        "pairing: this device's keystore did not keep its new keys"
                    );
                    self.end_comparison(
                        session_id,
                        PairingComparisonEndReason::KeystoreUnavailable,
                    );
                    PairingServiceError::KeystoreUnavailable
                }
                error => rejected("authorization proposal")(error),
            })
    }

    fn device_limit_reached(&self, peer: AuthenticatedTransportPeer) {
        let Ok(state) = self.lock_state() else {
            return;
        };
        for (session_id, handoff) in &state.authenticated {
            if handoff.claim.transcript().challenge.approver_endpoint_id == peer.endpoint_id() {
                let _ = self.device_limit_refusals.send(PairingDeviceLimitReached {
                    session_id: *session_id,
                });
            }
        }
    }

    async fn comparison_transcript(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
        let state = self
            .lock_state()
            .map_err(|_| PairingServiceError::Rejected)?;
        let handoff = state
            .authenticated
            .get(&session_id)
            .ok_or(PairingServiceError::Rejected)?;
        if peer.endpoint_id() != handoff.claim.transcript().challenge.approver_endpoint_id {
            return Err(PairingServiceError::Rejected);
        }
        Ok(handoff.claim.transcript().clone())
    }

    async fn begin_comparison(
        &self,
        peer: AuthenticatedTransportPeer,
        commit: hub_core::pairing::PairingComparisonCommit,
        exporter: PairingExporterSecret,
    ) -> Result<
        (
            hub_core::pairing::PairingComparisonReveal,
            Self::ComparisonPending,
        ),
        PairingServiceError,
    > {
        let now = self.clock.now();
        let session_id = commit.session_id;
        let mut state = self
            .lock_state()
            .map_err(|_| PairingServiceError::Rejected)?;
        let mut end = None;
        let result = (|| {
            let PairingServiceState {
                authenticated,
                entropy,
                ..
            } = &mut *state;
            let handoff = authenticated
                .get_mut(&session_id)
                .ok_or(PairingServiceError::Rejected)?;
            let transcript = handoff.claim.transcript();
            if peer.endpoint_id() != transcript.challenge.approver_endpoint_id {
                end = Some(PairingComparisonEndReason::InvalidProof);
                return Err(PairingServiceError::ComparisonInvalid);
            }
            let auto_opens = {
                #[cfg(test)]
                {
                    matches!(handoff.comparison, ComparisonState::AutoConfirmed)
                        && self
                            .auto_match_comparison
                            .load(std::sync::atomic::Ordering::SeqCst)
                }
                #[cfg(not(test))]
                {
                    false
                }
            };
            if !matches!(handoff.comparison, ComparisonState::Awaiting) && !auto_opens {
                end = Some(PairingComparisonEndReason::Repeated);
                return Err(PairingServiceError::ComparisonEnded);
            }
            let digest = hub_core::pairing::derive_pairing_transcript_digest(transcript)
                .map_err(|_| PairingServiceError::ComparisonInvalid)?;
            if commit.session_id != transcript.offer.session_id
                || commit.transcript_digest != digest
                || commit.validate_shape().is_err()
            {
                end = Some(PairingComparisonEndReason::InvalidProof);
                return Err(PairingServiceError::ComparisonInvalid);
            }
            let display_name = match &commit.approver_profile {
                Some(bytes) => {
                    let card = bytes
                        .decode()
                        .map_err(|_| PairingServiceError::ComparisonInvalid)?;
                    if card.unsigned.account_id != transcript.challenge.requested_account_id
                        || card.unsigned.signer_device_id != transcript.challenge.approver_device_id
                        || card.unsigned.signer_device_generation
                            != transcript.challenge.approver_device_generation
                        || hub_crypto::verify_profile_card(
                            &card,
                            &handoff.verified_approver_manifest,
                        )
                        .is_err()
                    {
                        end = Some(PairingComparisonEndReason::InvalidProof);
                        return Err(PairingServiceError::ComparisonInvalid);
                    }
                    Some(card.unsigned.display_name.clone())
                }
                None => None,
            };
            let mut nonce = [0_u8; 32];
            entropy
                .fill(&mut nonce)
                .map_err(|_| PairingServiceError::ComparisonInvalid)?;
            if nonce.iter().all(|byte| *byte == 0) {
                end = Some(PairingComparisonEndReason::InvalidProof);
                return Err(PairingServiceError::ComparisonInvalid);
            }
            let initiator_nonce = hub_core::wire::PairingNonce::from_bytes(nonce);
            handoff.comparison = ComparisonState::Offered {
                commit: commit.clone(),
                initiator_nonce,
                exporter,
            };
            let display = display_name;
            Ok((
                hub_core::pairing::PairingComparisonReveal {
                    version: hub_core::wire::WireVersion::new(),
                    session_id,
                    transcript_digest: digest,
                    role: hub_core::wire::PairingConfirmationRole::INITIATOR,
                    nonce: initiator_nonce,
                    ext: Default::default(),
                },
                display,
            ))
        })();
        let (reveal, display_name) = match result {
            Ok(value) => value,
            Err(error) => {
                if let Some(reason) = end {
                    self.end_comparison_locked(
                        &mut state,
                        session_id,
                        reason,
                        now.wall_ms(),
                        now.monotonic_ms(),
                    );
                }
                return Err(error);
            }
        };
        let _ = display_name;
        Ok((reveal, session_id))
    }

    fn finish_comparison(
        &self,
        session_id: Self::ComparisonPending,
        approver_reveal: hub_core::pairing::PairingComparisonReveal,
    ) -> Result<(), PairingServiceError> {
        let now = self.clock.now();
        let mut state = self
            .lock_state()
            .map_err(|_| PairingServiceError::Rejected)?;
        let mut end = None;
        let result = (|| {
            let handoff = state
                .authenticated
                .get_mut(&session_id)
                .ok_or(PairingServiceError::ComparisonEnded)?;
            let transcript = handoff.claim.transcript().clone();
            let ComparisonState::Offered {
                commit,
                initiator_nonce,
                exporter,
            } = &handoff.comparison
            else {
                end = Some(PairingComparisonEndReason::Repeated);
                return Err(PairingServiceError::ComparisonEnded);
            };
            let digest =
                hub_core::pairing::derive_pairing_transcript_digest(&transcript).map_err(|_| {
                    end = Some(PairingComparisonEndReason::InvalidProof);
                    PairingServiceError::ComparisonInvalid
                })?;
            if approver_reveal.session_id != session_id
                || approver_reveal.transcript_digest != digest
                || approver_reveal.role != hub_core::wire::PairingConfirmationRole::APPROVER
            {
                end = Some(PairingComparisonEndReason::InvalidProof);
                return Err(PairingServiceError::ComparisonInvalid);
            }
            let secret = hub_crypto::pairing::derive_pairing_comparison(
                exporter,
                &transcript,
                commit,
                initiator_nonce,
                &approver_reveal.nonce,
            )
            .map_err(|_| {
                end = Some(PairingComparisonEndReason::InvalidProof);
                PairingServiceError::ComparisonInvalid
            })?;
            let prompt = crate::PairingComparisonPrompt {
                session_id,
                words: secret.words(),
                account_id: transcript.challenge.requested_account_id,
                display_name: match &commit.approver_profile {
                    Some(bytes) => bytes.decode().ok().map(|card| card.unsigned.display_name),
                    None => None,
                },
                expires_in: std::time::Duration::from_millis(
                    hub_core::limits::PAIRING_COMPARISON_TTL_MS,
                ),
            };
            handoff.comparison = ComparisonState::Ready {
                secret,
                prompt: prompt.clone(),
                local: None,
            };
            #[cfg(test)]
            if self
                .auto_match_comparison
                .load(std::sync::atomic::Ordering::SeqCst)
                && let ComparisonState::Ready { local, .. } = &mut handoff.comparison
            {
                *local = Some(crate::PairingComparisonDecision::Match);
                let _ = handoff
                    .comparison_watch
                    .send(Some(crate::PairingComparisonDecision::Match));
            }
            let _ = self
                .comparison_events
                .send(PairingComparisonEvent::Ready(prompt));
            Ok(())
        })();
        if let Err(error) = result {
            if let Some(reason) = end {
                self.end_comparison_locked(
                    &mut state,
                    session_id,
                    reason,
                    now.wall_ms(),
                    now.monotonic_ms(),
                );
            }
            return Err(error);
        }
        Ok(())
    }

    fn abort_comparison(&self, session_id: Self::ComparisonPending) {
        self.end_comparison(session_id, PairingComparisonEndReason::Interrupted);
    }

    async fn confirm_comparison(
        &self,
        peer: AuthenticatedTransportPeer,
        confirm: hub_core::pairing::PairingComparisonConfirm,
    ) -> Result<hub_net::PairingComparisonAnswer, PairingServiceError> {
        let now = self.clock.now();
        let mut receiver = {
            let mut state = self
                .lock_state()
                .map_err(|_| PairingServiceError::Rejected)?;
            let mut handoff = state
                .authenticated
                .remove(&confirm.session_id)
                .ok_or(PairingServiceError::ComparisonEnded)?;
            if peer.endpoint_id() != handoff.claim.transcript().challenge.approver_endpoint_id {
                state.authenticated.insert(confirm.session_id, handoff);
                return Err(PairingServiceError::Rejected);
            }
            let transcript = handoff.claim.transcript().clone();
            let comparison = std::mem::replace(&mut handoff.comparison, ComparisonState::Awaiting);
            match comparison {
                ComparisonState::Confirmed { secret } => {
                    if secret
                        .verify_confirmation(
                            hub_core::wire::PairingConfirmationRole::APPROVER,
                            &transcript,
                            &confirm.tag,
                        )
                        .is_err()
                    {
                        self.end_comparison_locked(
                            &mut state,
                            confirm.session_id,
                            PairingComparisonEndReason::InvalidProof,
                            now.wall_ms(),
                            now.monotonic_ms(),
                        );
                        return Err(PairingServiceError::ComparisonEnded);
                    }
                    let answer = joiner_confirmation(&secret, &transcript, confirm.session_id)?;
                    #[cfg(test)]
                    let answer = self.maybe_answer_wrong_comparison_tag(answer);
                    handoff.comparison = ComparisonState::Confirmed { secret };
                    state.authenticated.insert(confirm.session_id, handoff);
                    return Ok(hub_net::PairingComparisonAnswer::Confirmed(answer));
                }
                ComparisonState::Ready {
                    secret,
                    prompt,
                    local,
                    ..
                } => {
                    if secret
                        .verify_confirmation(
                            hub_core::wire::PairingConfirmationRole::APPROVER,
                            &transcript,
                            &confirm.tag,
                        )
                        .is_err()
                    {
                        self.end_comparison_locked(
                            &mut state,
                            confirm.session_id,
                            PairingComparisonEndReason::InvalidProof,
                            now.wall_ms(),
                            now.monotonic_ms(),
                        );
                        return Err(PairingServiceError::ComparisonEnded);
                    }
                    if local == Some(crate::PairingComparisonDecision::Match) {
                        let answer = joiner_confirmation(&secret, &transcript, confirm.session_id)?;
                        #[cfg(test)]
                        let answer = self.maybe_answer_wrong_comparison_tag(answer);
                        handoff.comparison = ComparisonState::Confirmed { secret };
                        state.authenticated.insert(confirm.session_id, handoff);
                        let _ = self
                            .comparison_events
                            .send(PairingComparisonEvent::Confirmed);
                        return Ok(hub_net::PairingComparisonAnswer::Confirmed(answer));
                    }
                    handoff.comparison = ComparisonState::Ready {
                        secret,
                        prompt,
                        local,
                    };
                    let receiver = handoff.comparison_watch.subscribe();
                    state.authenticated.insert(confirm.session_id, handoff);
                    receiver
                }
                _ => {
                    self.end_comparison_locked(
                        &mut state,
                        confirm.session_id,
                        PairingComparisonEndReason::InvalidProof,
                        now.wall_ms(),
                        now.monotonic_ms(),
                    );
                    return Err(PairingServiceError::ComparisonEnded);
                }
            }
        };
        if !matches!(
            *receiver.borrow(),
            Some(crate::PairingComparisonDecision::Match)
        ) {
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(hub_core::limits::PAIRING_COMPARISON_POLL_WAIT_MS),
                receiver.changed(),
            )
            .await;
        }
        let mut state = self
            .lock_state()
            .map_err(|_| PairingServiceError::Rejected)?;
        let mut handoff = state
            .authenticated
            .remove(&confirm.session_id)
            .ok_or(PairingServiceError::ComparisonEnded)?;
        let transcript = handoff.claim.transcript().clone();
        let comparison = std::mem::replace(&mut handoff.comparison, ComparisonState::Awaiting);
        match comparison {
            ComparisonState::Ready {
                secret,
                prompt,
                local,
            } => {
                if local != Some(crate::PairingComparisonDecision::Match) {
                    handoff.comparison = ComparisonState::Ready {
                        secret,
                        prompt,
                        local,
                    };
                    state.authenticated.insert(confirm.session_id, handoff);
                    return Ok(hub_net::PairingComparisonAnswer::Pending(joiner_pending(
                        &transcript,
                        confirm.session_id,
                    )?));
                }
                let answer = joiner_confirmation(&secret, &transcript, confirm.session_id)?;
                #[cfg(test)]
                let answer = self.maybe_answer_wrong_comparison_tag(answer);
                handoff.comparison = ComparisonState::Confirmed { secret };
                state.authenticated.insert(confirm.session_id, handoff);
                let _ = self
                    .comparison_events
                    .send(PairingComparisonEvent::Confirmed);
                Ok(hub_net::PairingComparisonAnswer::Confirmed(answer))
            }
            other => {
                handoff.comparison = other;
                state.authenticated.insert(confirm.session_id, handoff);
                Ok(hub_net::PairingComparisonAnswer::Pending(joiner_pending(
                    &transcript,
                    confirm.session_id,
                )?))
            }
        }
    }

    /// Decision (2026-11-15): close code 3 may end a session after the authorization is
    /// staged, but only from the session's authenticated approver endpoint; once the handoff
    /// moved to bootstrap an installed bootstrap ignores it.
    fn comparison_ended_by_peer(&self, peer: AuthenticatedTransportPeer) {
        #[cfg(test)]
        peer_ends_for_test()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(*peer.endpoint_id().as_bytes());
        let Ok(state) = self.lock_state() else {
            return;
        };
        let session = state
            .authenticated
            .iter()
            .find(|(_, handoff)| {
                handoff.claim.transcript().challenge.approver_endpoint_id == peer.endpoint_id()
            })
            .map(|(session_id, _)| *session_id)
            .or_else(|| state.registry.pinned_session(peer.endpoint_id()));
        drop(state);
        if let Some(session_id) = session {
            self.end_comparison(session_id, PairingComparisonEndReason::PeerRejected);
        }
    }
}

fn joiner_confirmation(
    secret: &hub_crypto::pairing::PairingComparisonSecret,
    transcript: &PairingPreAuthorizationTranscript,
    session_id: PairingSessionId,
) -> Result<hub_core::pairing::PairingComparisonConfirm, PairingServiceError> {
    Ok(hub_core::pairing::PairingComparisonConfirm {
        version: hub_core::wire::WireVersion::new(),
        session_id,
        transcript_digest: hub_core::pairing::derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingServiceError::ComparisonInvalid)?,
        role: hub_core::wire::PairingConfirmationRole::INITIATOR,
        tag: secret
            .confirmation(
                hub_core::wire::PairingConfirmationRole::INITIATOR,
                transcript,
            )
            .map_err(|_| PairingServiceError::ComparisonInvalid)?,
        ext: Default::default(),
    })
}

fn joiner_pending(
    transcript: &PairingPreAuthorizationTranscript,
    session_id: PairingSessionId,
) -> Result<hub_core::pairing::PairingComparisonPending, PairingServiceError> {
    Ok(hub_core::pairing::PairingComparisonPending {
        version: hub_core::wire::WireVersion::new(),
        session_id,
        transcript_digest: hub_core::pairing::derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingServiceError::ComparisonInvalid)?,
        ext: Default::default(),
    })
}

impl<E, C> PairingConfirmationService<E, C>
where
    E: EntropySource,
    C: PairingClock,
{
    /// The person on this device answered the words.
    pub fn answer_comparison(
        &self,
        session_id: PairingSessionId,
        decision: crate::PairingComparisonDecision,
    ) -> Result<(), PairingConfirmationServiceError> {
        let now = self.clock.now();
        let mut state = self.lock_state()?;
        let Some(handoff) = state.authenticated.get_mut(&session_id) else {
            return Err(PairingConfirmationServiceError::MissingAuthenticatedHandoff);
        };
        let ComparisonState::Ready { local, .. } = &mut handoff.comparison else {
            return Err(PairingConfirmationServiceError::ComparisonNotReady);
        };
        if *local == Some(decision) {
            return Ok(());
        }
        if local.is_some() {
            return Err(PairingConfirmationServiceError::ComparisonAlreadyAnswered);
        }
        *local = Some(decision);
        if decision == crate::PairingComparisonDecision::Mismatch {
            self.end_comparison_locked(
                &mut state,
                session_id,
                PairingComparisonEndReason::LocalMismatch,
                now.wall_ms(),
                now.monotonic_ms(),
            );
            return Ok(());
        }
        let _ = handoff.comparison_watch.send(Some(decision));
        Ok(())
    }

    /// Ends a comparison that ran past its 120 second life; the attempt owner calls this.
    pub(crate) fn comparison_timed_out(&self, session_id: PairingSessionId) {
        let now = self.clock.now();
        if let Ok(mut state) = self.lock_state() {
            self.end_comparison_locked(
                &mut state,
                session_id,
                PairingComparisonEndReason::TimedOut,
                now.wall_ms(),
                now.monotonic_ms(),
            );
        }
    }

    fn end_comparison(&self, session_id: PairingSessionId, reason: PairingComparisonEndReason) {
        let now = self.clock.now();
        if let Ok(mut state) = self.lock_state() {
            self.end_comparison_locked(
                &mut state,
                session_id,
                reason,
                now.wall_ms(),
                now.monotonic_ms(),
            );
        }
    }

    fn end_comparison_locked(
        &self,
        state: &mut PairingServiceState<E>,
        session_id: PairingSessionId,
        reason: PairingComparisonEndReason,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) {
        state.authenticated.remove(&session_id);
        let _ = state
            .registry
            .cancel(session_id, now_wall_ms, now_monotonic_ms);
        let _ = self
            .comparison_events
            .send(PairingComparisonEvent::Ended(reason));
    }

    #[cfg(all(test, windows))]
    pub(crate) fn comparison_confirm_for_test(
        &self,
        session_id: PairingSessionId,
        role: hub_core::wire::PairingConfirmationRole,
    ) -> hub_core::pairing::PairingComparisonConfirm {
        let state = self.lock_state().unwrap();
        let handoff = state.authenticated.get(&session_id).unwrap();
        let ComparisonState::Ready { secret, .. } = &handoff.comparison else {
            panic!("comparison is not ready");
        };
        joiner_confirmation(secret, handoff.claim.transcript(), session_id)
            .map(|mut confirm| {
                confirm.role = role;
                confirm.tag = secret
                    .confirmation(role, handoff.claim.transcript())
                    .unwrap();
                confirm
            })
            .unwrap()
    }

    /// Test-only: the next own-tag answer carries a wrong tag, as a faulty joiner would send.
    #[cfg(all(test, windows))]
    pub(crate) fn answer_wrong_comparison_tag_for_test(&self) {
        self.answer_wrong_comparison_tag
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    fn maybe_answer_wrong_comparison_tag(
        &self,
        mut answer: hub_core::pairing::PairingComparisonConfirm,
    ) -> hub_core::pairing::PairingComparisonConfirm {
        if self
            .answer_wrong_comparison_tag
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            let mut tag = *answer.tag.as_bytes();
            tag[0] ^= 1;
            answer.tag = hub_core::wire::PairingComparisonTag::from_bytes(tag);
        }
        answer
    }

    #[cfg(test)]
    pub(crate) fn auto_match_comparisons_for_test(&self) {
        self.auto_match_comparison
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn auto_match_comparisons_for_test_enabled(&self) -> bool {
        self.auto_match_comparison
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn comparison_is_auto_confirmed_for_test(
        &self,
        session_id: PairingSessionId,
    ) -> bool {
        self.lock_state().is_ok_and(|state| {
            state.authenticated.get(&session_id).is_some_and(|handoff| {
                matches!(
                    handoff.comparison,
                    ComparisonState::AutoConfirmed
                        | ComparisonState::Offered { .. }
                        | ComparisonState::Ready { .. }
                        | ComparisonState::Confirmed { .. }
                )
            })
        })
    }

    /// The T49 gate tests need the person to answer explicitly.
    #[cfg(all(test, windows))]
    pub(crate) fn manual_comparison_for_test(&self) {
        self.auto_match_comparison
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    fn prepare_locked(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: PairingConfirmation,
    ) -> Result<(PairingConfirmation, PendingPairingClaim), PairingConfirmationServiceError> {
        let reserved = self.reserve_for_prepare(peer, &transcript)?;
        let verified = match verify_pairing_approver_proof(&transcript, &[], peer) {
            Ok(verified) => verified,
            Err(error) => {
                self.record_failed_reserved(reserved);
                return Err(PairingConfirmationError::Admission(error).into());
            }
        };
        self.finish_verified_prepare(
            reserved,
            verified,
            transcript,
            exporter_secret,
            approver_confirmation,
        )
    }

    fn reserve_for_prepare(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<ReservedPairingClaim, PairingConfirmationServiceError> {
        let now = self.clock.now();
        let session_id = transcript.offer.session_id;
        let mut state = self.lock_state()?;
        prune_authenticated(&mut state.authenticated, now.monotonic_ms());
        prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
        let claim_token = match state.registry.reserve_claim(
            session_id,
            peer.endpoint_id(),
            now.wall_ms(),
            now.monotonic_ms(),
        )? {
            PairingClaimReservation::Reserved(token) => token,
            PairingClaimReservation::Busy => {
                return Err(PairingConfirmationServiceError::Busy);
            }
        };
        if let Err(error) = validate_pairing_claim_offer(
            &mut state.registry,
            transcript,
            claim_token,
            peer,
            now.wall_ms(),
            now.monotonic_ms(),
        ) {
            let _ = state.registry.record_failed_attempt(
                claim_token,
                now.wall_ms(),
                now.monotonic_ms(),
            );
            return Err(PairingConfirmationError::Admission(error).into());
        }
        if state.authenticated.contains_key(&session_id)
            || state.pending_handoffs.contains(&session_id)
            || state.bootstrapping.contains(&session_id)
            || state.installed_bootstraps.contains_key(&session_id)
        {
            state
                .registry
                .release_claim(claim_token, now.wall_ms(), now.monotonic_ms())?;
            return Err(PairingConfirmationServiceError::DuplicateAuthenticatedHandoff);
        }
        if state
            .authenticated
            .len()
            .saturating_add(state.pending_handoffs.len())
            .saturating_add(state.bootstrapping.len())
            .saturating_add(state.installed_bootstraps.len())
            >= MAX_AUTHENTICATED_HANDOFFS
        {
            state
                .registry
                .release_claim(claim_token, now.wall_ms(), now.monotonic_ms())?;
            return Err(PairingConfirmationServiceError::AuthenticatedHandoffLimit);
        }
        let inserted = state.pending_handoffs.insert(session_id);
        debug_assert!(inserted);
        Ok(ReservedPairingClaim {
            session_id,
            claim_token,
        })
    }

    fn finish_verified_prepare(
        &self,
        reserved: ReservedPairingClaim,
        verified: crate::VerifiedPairingApproverProof,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        approver_confirmation: PairingConfirmation,
    ) -> Result<(PairingConfirmation, PendingPairingClaim), PairingConfirmationServiceError> {
        let now = self.clock.now();
        let verified_approver_manifest = verified.manifest().clone();
        let mut state = self.lock_state()?;
        if !state.pending_handoffs.contains(&reserved.session_id) {
            return Err(PairingConfirmationServiceError::MissingPendingHandoff);
        }

        let PairingServiceState {
            registry,
            entropy,
            pending_handoffs,
            ..
        } = &mut *state;
        let prepared = prepare_verified_pairing_confirmation(
            registry,
            reserved.claim_token,
            verified,
            &transcript,
            &exporter_secret,
            &approver_confirmation,
            self.initiator.encryption_key(),
            entropy,
            now.wall_ms(),
            now.monotonic_ms(),
        );
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                pending_handoffs.remove(&reserved.session_id);
                let _ = registry.record_failed_attempt(
                    reserved.claim_token,
                    now.wall_ms(),
                    now.monotonic_ms(),
                );
                return Err(error.into());
            }
        };
        let confirmation = prepared.initiator_confirmation().clone();
        Ok((
            confirmation,
            PendingPairingClaim {
                session_id: reserved.session_id,
                prepared,
                verified_approver_manifest,
            },
        ))
    }

    fn fail_reserved(&self, reserved: ReservedPairingClaim) {
        let now = self.clock.now();
        if let Ok(mut state) = self.lock_state() {
            state.pending_handoffs.remove(&reserved.session_id);
            let _ = state.registry.release_claim(
                reserved.claim_token,
                now.wall_ms(),
                now.monotonic_ms(),
            );
        }
    }

    fn record_failed_reserved(&self, reserved: ReservedPairingClaim) {
        let now = self.clock.now();
        if let Ok(mut state) = self.lock_state() {
            state.pending_handoffs.remove(&reserved.session_id);
            let _ = state.registry.record_failed_attempt(
                reserved.claim_token,
                now.wall_ms(),
                now.monotonic_ms(),
            );
        }
    }

    fn finalize_locked(
        &self,
        pending: PendingPairingClaim,
        delivery: PairingResponseDelivery,
    ) -> Result<(), PairingConfirmationServiceError> {
        let now = self.clock.now();
        let mut state = self.lock_state()?;
        if !state.pending_handoffs.remove(&pending.session_id) {
            return Err(PairingConfirmationServiceError::MissingPendingHandoff);
        }
        match delivery {
            PairingResponseDelivery::Acknowledged => {
                debug_assert!(!state.authenticated.contains_key(&pending.session_id));
                debug_assert!(
                    state
                        .authenticated
                        .len()
                        .saturating_add(state.bootstrapping.len())
                        .saturating_add(state.installed_bootstraps.len())
                        < MAX_AUTHENTICATED_HANDOFFS
                );
                let completed = complete_pairing_confirmation(
                    &mut state.registry,
                    pending.prepared,
                    now.wall_ms(),
                    now.monotonic_ms(),
                )?;
                let (authenticated, session_secret) = completed.into_parts();
                let replaced = state.authenticated.insert(
                    pending.session_id,
                    AuthenticatedPairingHandoff {
                        claim: authenticated,
                        session_secret,
                        verified_approver_manifest: pending.verified_approver_manifest,
                        bootstrap_install_event_pending: false,
                        comparison: {
                            #[cfg(test)]
                            {
                                if self
                                    .auto_match_comparison
                                    .load(std::sync::atomic::Ordering::SeqCst)
                                {
                                    ComparisonState::AutoConfirmed
                                } else {
                                    ComparisonState::Awaiting
                                }
                            }
                            #[cfg(not(test))]
                            {
                                ComparisonState::Awaiting
                            }
                        },
                        comparison_watch: watch::channel(None).0,
                    },
                );
                debug_assert!(replaced.is_none());
            }
            PairingResponseDelivery::Failed => abort_pairing_confirmation(
                &mut state.registry,
                pending.prepared,
                now.wall_ms(),
                now.monotonic_ms(),
            )?,
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingConfirmationServiceError {
    #[error("pairing service state is unavailable")]
    Unavailable,
    #[error("pairing session already has an in-flight claim")]
    Busy,
    #[error("pairing QR payload does not match the local initiator device keys")]
    InitiatorKeyMismatch,
    #[error("authenticated pairing handoff limit is reached")]
    AuthenticatedHandoffLimit,
    #[error("authenticated pairing handoff already exists")]
    DuplicateAuthenticatedHandoff,
    #[error("pairing comparison is not confirmed")]
    ComparisonNotConfirmed,
    #[error("pairing comparison is not ready")]
    ComparisonNotReady,
    #[error("pairing comparison was already answered")]
    ComparisonAlreadyAnswered,
    #[error("pairing service has no matching pending handoff")]
    MissingPendingHandoff,
    #[error("pairing service has no matching authenticated handoff")]
    MissingAuthenticatedHandoff,
    #[error("authenticated pairing handoff expired")]
    ExpiredAuthenticatedHandoff,
    #[error("authenticated pairing reconnect peer does not match")]
    AuthenticatedPeerMismatch,
    #[error("pairing authorization request does not match authenticated transcript")]
    AuthorizationRequestMismatch,
    #[error("pairing initial route lifetime is invalid or exceeds the supported clock range")]
    InvalidInitialRouteLifetime,
    #[error("durable pairing identity staging is disabled")]
    IdentityStagingDisabled,
    #[error("durable pairing identity conflicts with the authorization proposal")]
    IdentityStagingConflict,
    #[error("durable pairing bootstrap installation is disabled")]
    BootstrapDisabled,
    #[error("pairing bootstrap proof is invalid")]
    InvalidBootstrap,
    #[error("pairing bootstrap state transition is invalid")]
    InvalidBootstrapState,
    #[error(transparent)]
    BootstrapStore(#[from] hub_store::PairingBootstrapStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    VaultAccess(#[from] VaultAccessError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Registry(#[from] PairingSessionRegistryError),
    #[error(transparent)]
    Confirmation(#[from] PairingConfirmationError),
}

fn pairing_initial_route(
    initiator: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    observed_now_ms: u64,
) -> Result<DeviceRouteEnvelope, PairingConfirmationServiceError> {
    if observed_now_ms == 0 {
        return Err(PairingConfirmationServiceError::InvalidInitialRouteLifetime);
    }
    let issued_at_ms = observed_now_ms;
    let expires_at_ms = issued_at_ms
        .checked_add(PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS)
        .ok_or(PairingConfirmationServiceError::InvalidInitialRouteLifetime)?;
    let mut direct_addresses = transcript
        .offer
        .direct_addresses
        .as_slice()
        .iter()
        .map(|address| {
            address
                .as_str()
                .parse::<SocketAddr>()
                .map(|address| match address {
                    SocketAddr::V4(address) => DirectRouteAddress::Ipv4 {
                        octets: address.ip().octets(),
                        port: address.port(),
                    },
                    SocketAddr::V6(address) => DirectRouteAddress::Ipv6 {
                        octets: address.ip().octets(),
                        port: address.port(),
                    },
                })
                .map_err(|_| PairingConfirmationServiceError::AuthorizationRequestMismatch)
        })
        .collect::<Result<Vec<_>, _>>()?;
    direct_addresses.sort_unstable();
    direct_addresses.dedup();
    let direct_addresses = DeviceRouteDirectAddresses::new(direct_addresses)?;
    let relay_urls = RelayUrls::new(transcript.offer.relay_urls.as_slice().to_vec())?;
    let hint_mode = match (direct_addresses.is_empty(), relay_urls.is_empty()) {
        (true, true) => DeviceRouteHintMode::ENDPOINT_ONLY,
        (false, true) => DeviceRouteHintMode::DIRECT_ONLY,
        (true, false) => DeviceRouteHintMode::RELAY_ONLY,
        (false, false) => DeviceRouteHintMode::DIRECT_AND_RELAY,
    };
    Ok(initiator.sign_device_route(DeviceRouteUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: transcript.challenge.requested_account_id,
        device_id: initiator.device_id(),
        device_generation: initiator.generation(),
        route_generation: 1,
        issued_at_ms,
        expires_at_ms,
        hint_mode,
        direct_addresses,
        relay_urls,
    })?)
}

fn prune_authenticated(
    authenticated: &mut BTreeMap<PairingSessionId, AuthenticatedPairingHandoff>,
    now_monotonic_ms: u64,
) {
    authenticated.retain(|_, handoff| !handoff.claim.is_expired(now_monotonic_ms));
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

mod bootstrap;
/// #13: a pairing step's refusal as the peer sees it, with its cause kept in the log.
pub(crate) fn rejected<E: fmt::Debug>(
    stage: &'static str,
) -> impl FnOnce(E) -> PairingServiceError {
    move |error| {
        tracing::debug!(stage, ?error, "pairing: a step was refused");
        PairingServiceError::Rejected
    }
}

/// Test-only: endpoints whose comparison-ended close code reached the service.
#[cfg(test)]
fn peer_ends_for_test() -> &'static Mutex<Vec<[u8; 32]>> {
    static ENDS: std::sync::OnceLock<Mutex<Vec<[u8; 32]>>> = std::sync::OnceLock::new();
    ENDS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Test-only: records that an authorization request for `session_id` reached the joiner.
#[cfg(test)]
fn record_authorization_proposal_for_test(session_id: PairingSessionId) {
    authorization_proposals_for_test()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(session_id);
}

/// Test-only: how many authorization requests for `session_id` reached the joiner.
#[cfg(all(test, windows))]
pub(crate) fn authorization_proposals_recorded_for_test(session_id: PairingSessionId) -> usize {
    authorization_proposals_for_test()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|recorded| **recorded == session_id)
        .count()
}

#[cfg(test)]
fn authorization_proposals_for_test() -> &'static Mutex<Vec<PairingSessionId>> {
    static PROPOSALS: std::sync::OnceLock<Mutex<Vec<PairingSessionId>>> =
        std::sync::OnceLock::new();
    PROPOSALS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Test-only: whether `endpoint_id` closed a pairing connection with the comparison-ended
/// close code and reached [`PairingConfirmationService::comparison_ended_by_peer`].
#[cfg(all(test, windows))]
pub(crate) fn peer_comparison_end_recorded_for_test(
    endpoint_id: &hub_core::ids::IrohEndpointId,
) -> bool {
    peer_ends_for_test()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(endpoint_id.as_bytes())
}

#[cfg(test)]
pub(crate) mod tests;
