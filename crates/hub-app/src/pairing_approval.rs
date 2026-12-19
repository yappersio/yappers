//! Approver-side pairing orchestration with a short root-unlock boundary.

use std::{fmt, sync::Arc};

use hub_core::{
    account_governance::{AccountGovernancePage, AccountGovernanceRequest},
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId},
    limits::PAIRING_SESSION_CONTROL_TTL_MS,
    pairing::{PairingPreAuthorizationTranscript, PairingSessionSecret},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, RootVaultSession, VerifiedPairingAuthorizationProposal,
};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, PairingClient, PairingClientError, PairingGovernanceProvider,
};

use crate::{
    HubApp, PairingClock, SystemPairingClock,
    pairing_authorization::{
        PairingRootAuthorizationError, PreparedPairingAuthorizationCeremony,
        QuarantinedDeviceAuthorization, authorize_prepared_pairing_device_with_outcome,
        load_current_governance, prepare_pairing_authorization,
    },
    pairing_bootstrap_source::{PairingBootstrapSource, PairingBootstrapSourceError},
};

const ROOT_AUTHORIZATION_STAGE_TTL_MS: u64 = 60_000;
const MAX_BOOTSTRAP_ATTEMPTS: usize = 3;
const BOOTSTRAP_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

/// The wall clock in ms (never below the time floor), its overflow named by the caller's error.
pub(crate) fn wall_time_ms_or<E>(overflow: E) -> Result<u64, E> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| overflow)
}

/// Whether a failed bootstrap delivery is worth another attempt.
pub(crate) fn retryable_bootstrap_error(error: &PairingApprovalError) -> bool {
    match error {
        // D7: a confirmed refusal is answered the same until its block ends.
        PairingApprovalError::Network(PairingClientError::Connect(error)) => error
            .peer_lacks_protocol()
            .is_none_or(|refusal| refusal.retry_after().is_none()),
        PairingApprovalError::Network(
            PairingClientError::Stream(_)
            | PairingClientError::Frame(_)
            | PairingClientError::Timeout,
        ) => true,
        _ => false,
    }
}

/// Network-verified proposal. Durable governance has not been snapshotted yet.
pub struct ReceivedPairingAuthorization {
    transcript: PairingPreAuthorizationTranscript,
    proposal: VerifiedPairingAuthorizationProposal,
    clock: Arc<dyn PairingClock>,
    /// The confirmation also carries the authority the approval prepared against.
    confirmed: crate::ConfirmedPairingComparison,
}

/// Stable governance snapshot prepared before root authority is unlocked.
pub struct PreparedPairingAuthorization {
    transcript: PairingPreAuthorizationTranscript,
    ceremony: PreparedPairingAuthorizationCeremony,
    clock: Arc<dyn PairingClock>,
    root_authorization_deadline_ms: u64,
}

/// Root-authorized device admission. Contains no root or QR secret material.
#[derive(Clone)]
pub struct AuthorizedPairingDevice {
    transcript: PairingPreAuthorizationTranscript,
    authorization: QuarantinedDeviceAuthorization,
    clock: Arc<dyn PairingClock>,
    view_refresh_degraded: bool,
    /// Whether this ceremony appended a new pending authorization; an already authorized
    /// offer is not rolled back.
    created: bool,
}

/// Exact root-free bundle, governance closure, and approver key reused by retries.
pub struct PreparedPairingBootstrapDelivery {
    source: PairingBootstrapSource,
    clock: Arc<dyn PairingClock>,
    bootstrap_deadline_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingBootstrapReport {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub authorization_operation_id: GovernanceOpId,
}

pub struct PairingApprovalUseCases<'app> {
    app: &'app HubApp,
    client: PairingClient,
    clock: Arc<dyn PairingClock>,
}

struct CurrentPairingGovernanceProvider<'source, 'store> {
    source: &'source PairingBootstrapSource,
    store: &'store hub_store::Store,
    app: &'store HubApp,
    observed_now_ms: u64,
}

impl PairingGovernanceProvider for CurrentPairingGovernanceProvider<'_, '_> {
    async fn accept_activation(
        &self,
        activation: &hub_core::governance::GovernanceEnvelope,
    ) -> bool {
        let Ok(payload) = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceActivatedPayload,
        >(activation.unsigned.id_body.action_payload.as_slice()) else {
            trace_pairing_activation("decode activation", "invalid payload");
            return false;
        };
        let bundle = self.source.bundle();
        let Ok(manifest) = bundle.manifest.decode() else {
            trace_pairing_activation("decode manifest", "unsupported or invalid body");
            return false;
        };
        if payload.account_id != manifest.id_body.account_id
            || payload.authorization_op_id != bundle.authorization_operation_id
            || payload.device_id != self.source.transcript().offer.initiator_device_id
            || payload.device_generation
                != self.source.transcript().offer.proposed_device_generation
        {
            trace_pairing_activation(
                "activation binding",
                "account, authorization or selector mismatch",
            );
            return false;
        }
        let authority =
            match crate::pairing_activation::accept_pairing_activation(self.store, activation) {
                Ok(authority) => authority,
                Err(error) => {
                    trace_pairing_activation("append activation", &error);
                    return false;
                }
            };
        self.source
            .admit_target_route(self.store, &authority, self.observed_now_ms);
        match self.app.install_current_authority(&authority) {
            Ok(()) => true,
            Err(error) => {
                trace_pairing_activation("install live activation authority", &error);
                false
            }
        }
    }
    async fn governance_pages(
        &self,
        request: &AccountGovernanceRequest,
    ) -> Option<Vec<AccountGovernancePage>> {
        if let Err(error) = self.source.ensure_current_governance(self.store) {
            trace_pairing_activation("governance pages frontier", &error);
            return None;
        }
        PairingGovernanceProvider::governance_pages(self.source, request).await
    }
}

/// Runs the comparison exchange with `gate` and then asks the joiner for its authorization
/// proposal. This is the product path for a caller that finished C1 and keeps the remaining
/// approval steps itself; the confirmed comparison never leaves the crate.
///
/// Only integration fixtures use this bridge; product code runs the three approval steps.
pub async fn request_pairing_authorization(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: PairingPreAuthorizationTranscript,
    device: Arc<DeviceKeyBundle>,
    now_ms: u64,
    gate: &dyn crate::PairingComparisonGate,
) -> Result<ReceivedPairingAuthorization, PairingApprovalError> {
    let confirmed = crate::pairing_comparison::compare_and_confirm(
        Arc::clone(app),
        endpoint,
        destination.clone(),
        &transcript,
        device,
        now_ms,
        gate,
    )
    .await?;
    match app
        .pairing_approval()
        .request_authorization(confirmed, endpoint, destination.clone(), transcript.clone())
        .await
    {
        Ok(received) => Ok(received),
        Err(error) => {
            crate::account_pairing_approval::end_joiner_comparison(
                endpoint,
                destination,
                &transcript,
            )
            .await;
            Err(error)
        }
    }
}

impl<'app> PairingApprovalUseCases<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            client: PairingClient::new(),
            clock: Arc::new(SystemPairingClock::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_clock<C: PairingClock>(app: &'app HubApp, clock: C) -> Self {
        Self {
            app,
            client: PairingClient::new(),
            clock: Arc::new(clock),
        }
    }

    /// Whether `account_id` already consumed this offer's pairing code.
    pub(crate) fn offer_was_approved(
        &self,
        account_id: AccountId,
        offer: &hub_core::pairing::PairingSessionOffer,
    ) -> Result<bool, PairingApprovalError> {
        crate::pairing_authorization::offer_was_approved(self.app.store(), account_id, offer)
            .map_err(PairingApprovalError::from)
    }

    /// Fetches and verifies the new device's proposal over authenticated Iroh. The confirmed
    /// comparison is the only way in: no proposal or root work exists before both people
    /// matched the words.
    pub async fn request_authorization(
        &self,
        confirmed: crate::ConfirmedPairingComparison,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        transcript: PairingPreAuthorizationTranscript,
    ) -> Result<ReceivedPairingAuthorization, PairingApprovalError> {
        let proposal = self
            .client
            .request_authorization_proposal(endpoint, destination, &transcript)
            .await?;
        Ok(ReceivedPairingAuthorization {
            transcript,
            proposal,
            clock: Arc::clone(&self.clock),
            confirmed,
        })
    }

    /// Loads a stable governance snapshot before UI code unlocks the root.
    pub fn prepare_root_authorization(
        &self,
        received: ReceivedPairingAuthorization,
    ) -> Result<PreparedPairingAuthorization, PairingApprovalError> {
        let ceremony = prepare_pairing_authorization(
            &received.proposal,
            self.app.store(),
            received.confirmed.captured_authority(),
        )?;
        let root_authorization_deadline_ms = deadline(
            received.clock.now().monotonic_ms(),
            ROOT_AUTHORIZATION_STAGE_TTL_MS,
        )?;
        Ok(PreparedPairingAuthorization {
            transcript: received.transcript,
            ceremony,
            clock: received.clock,
            root_authorization_deadline_ms,
        })
    }

    /// Writes the account's governance checkpoint when due, before
    /// [`Self::authorize_with_root`] signs the new device's authorization over it
    /// (`PreparedPairingAuthorizationCeremony::checkpoint_if_due`), and at once rebuilds the
    /// current authority and account view over it, so a later authorization failure leaves no
    /// stale derived state.
    pub fn checkpoint_before_authorization(
        &self,
        root: &RootVaultSession,
        approver: &DeviceKeyBundle,
        prepared: &mut PreparedPairingAuthorization,
    ) {
        let account_id = root.root().account_id();
        if !prepared
            .ceremony
            .checkpoint_if_due(root.root(), approver, self.app.store())
        {
            return;
        }
        if let Err(error) = self.app.rebuild_current_account_authority(account_id) {
            tracing::warn!(%error, "pairing: authority rebuild after the checkpoint deferred");
        } else if let Err(error) = self.app.rebuild_account_view(account_id) {
            tracing::warn!(%error, "pairing: account view rebuild after the checkpoint deferred");
        }
    }

    /// Consumes root authority for one authorization and returns the still-unlocked session.
    /// The caller keeps it only until the approval call ends, for the abandoned-approval
    /// withdrawal, and drops it with the existing root handle.
    pub fn authorize_with_root(
        &self,
        root: RootVaultSession,
        prepared: PreparedPairingAuthorization,
    ) -> Result<(AuthorizedPairingDevice, RootVaultSession), PairingApprovalError> {
        require_before_deadline(
            prepared.clock.now().monotonic_ms(),
            prepared.root_authorization_deadline_ms,
        )?;
        let catalog = self.app.mailbox_catalog().ok();
        let (outcome, root) = authorize_prepared_pairing_device_with_outcome(
            root,
            prepared.ceremony,
            self.app.store(),
            |store| {
                catalog
                    .as_ref()
                    .and_then(|catalog| catalog.pin(store))
                    .map(|pin| pin.service_key())
            },
        )?;
        admit_initial_route_cache(
            self.app,
            &outcome.authorization,
            prepared.clock.now().wall_ms(),
        );
        let account_id = outcome.authorization.manifest().id_body.account_id;
        let governance_heads = outcome.authorization.governance().frontier();
        let checkpoint_stale = self
            .app
            .store()
            .account_views()
            .current_header(account_id)
            .ok()
            .flatten()
            .is_none_or(|header| header.governance_heads.as_slice() != governance_heads);
        let authority_refresh_degraded = self
            .app
            .rebuild_current_account_authority(account_id)
            .is_err();
        let view_refresh_degraded = authority_refresh_degraded
            || crate::account_view_publication::retry_view_publication(|| {
                self.app.rebuild_account_view(account_id)
            })
            .is_err();
        if !view_refresh_degraded && (outcome.changed || checkpoint_stale) {
            self.app.notify_account_state_changed(account_id);
        }
        Ok((
            AuthorizedPairingDevice {
                transcript: prepared.transcript,
                authorization: outcome.authorization,
                clock: prepared.clock,
                view_refresh_degraded,
                created: outcome.changed,
            },
            root,
        ))
    }

    /// Rolls back a pending authorization whose joiner never acknowledged the bootstrap.
    /// The device never completed the final transcript, so the approval leaves no active or
    /// pending device; a joiner that activated first wins and is left alone.
    ///
    /// `root` is the session [`Self::authorize_with_root`] returned for this same approval
    /// call, so an app-password account is not asked to unlock a root the platform cannot seal.
    pub(crate) async fn withdraw_abandoned_pairing(
        &self,
        root: RootVaultSession,
        authorized: &AuthorizedPairingDevice,
    ) -> Result<AbandonedPairingWithdrawal, PairingApprovalError> {
        let account_id = authorized.account_id();
        let device_id = authorized.device_id();
        let device_generation = authorized.device_generation();
        let state =
            pairing_generation_state(self.app.store(), account_id, device_id, device_generation)?;
        // DEV-03: the joiner's activation through pairing recovery may have won before the
        // bootstrap failure: the device is then active and this approval is a success.
        if state == PairingGenerationState::Active {
            root.lock();
            return Ok(AbandonedPairingWithdrawal::Activated);
        }
        // This call added nothing (the offer was already authorized) and the generation is not
        // active: there is nothing it may withdraw.
        if !authorized.created() || state == PairingGenerationState::Revoked {
            root.lock();
            return Ok(AbandonedPairingWithdrawal::AlreadyRevoked);
        }
        self.withdraw_pending_generation(root, account_id, device_id, device_generation)
    }

    fn withdraw_pending_generation(
        &self,
        root: RootVaultSession,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<AbandonedPairingWithdrawal, PairingApprovalError> {
        use crate::DeviceManagementError::{
            DeviceGenerationNotActive, StaleAccountView, StaleRevokeCeremony,
        };
        let devices = self.app.devices();
        // A retry prepares against a fresh snapshot. Check pending membership
        // in that very snapshot so an intervening activation always wins.
        let mut attempt = 0;
        let result = loop {
            attempt += 1;
            match devices.withdraw_pending(&root, device_id, device_generation) {
                Ok(_) => break Ok(AbandonedPairingWithdrawal::Withdrawn),
                Err(
                    error @ (StaleAccountView | StaleRevokeCeremony | DeviceGenerationNotActive),
                ) => {
                    match pairing_generation_state(
                        self.app.store(),
                        account_id,
                        device_id,
                        device_generation,
                    )? {
                        PairingGenerationState::Active => {
                            break Ok(AbandonedPairingWithdrawal::Activated);
                        }
                        PairingGenerationState::Revoked => {
                            break Ok(AbandonedPairingWithdrawal::AlreadyRevoked);
                        }
                        PairingGenerationState::Pending if attempt < 4 => continue,
                        PairingGenerationState::Pending => {
                            break Err(PairingApprovalError::Withdraw(error));
                        }
                    }
                }
                Err(error) => break Err(PairingApprovalError::Withdraw(error)),
            }
        };
        root.lock();
        result
    }

    /// Freezes one exact root-free source before the first delivery attempt.
    pub fn prepare_bootstrap(
        &self,
        approver: Arc<DeviceKeyBundle>,
        authorized: &AuthorizedPairingDevice,
    ) -> Result<PreparedPairingBootstrapDelivery, PairingApprovalError> {
        let source = PairingBootstrapSource::prepare(
            &authorized.authorization,
            authorized.transcript.clone(),
            approver,
            self.app.store(),
        )?;
        Ok(PreparedPairingBootstrapDelivery {
            source,
            clock: Arc::clone(&authorized.clock),
            bootstrap_deadline_ms: deadline(
                authorized.clock.now().monotonic_ms(),
                PAIRING_SESSION_CONTROL_TTL_MS,
            )?,
        })
    }

    /// [`Self::send_bootstrap`], attempted up to three times while it fails retryably; a
    /// retryable error back means the attempts ran out.
    pub(crate) async fn send_bootstrap_retrying<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        session_secret: &PairingSessionSecret,
        prepared: &PreparedPairingBootstrapDelivery,
        entropy: &mut E,
    ) -> Result<PairingBootstrapReport, PairingApprovalError> {
        let mut attempt = 1;
        loop {
            match self
                .send_bootstrap(
                    endpoint,
                    destination.clone(),
                    session_secret,
                    prepared,
                    entropy,
                )
                .await
            {
                Err(error)
                    if attempt < MAX_BOOTSTRAP_ATTEMPTS && retryable_bootstrap_error(&error) =>
                {
                    attempt += 1;
                    tokio::time::sleep(BOOTSTRAP_RETRY_DELAY).await;
                }
                sent => return sent,
            }
        }
    }

    /// Retries the exact prepared bundle without rebuilding it or unlocking root.
    pub async fn send_bootstrap<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        session_secret: &PairingSessionSecret,
        prepared: &PreparedPairingBootstrapDelivery,
        entropy: &mut E,
    ) -> Result<PairingBootstrapReport, PairingApprovalError> {
        let source = &prepared.source;
        #[cfg(test)]
        {
            wait_for_held_bootstrap_for_test(source.transcript().offer.session_id).await;
            if take_failed_bootstrap_for_test(source.transcript().offer.session_id) {
                return Err(PairingClientError::BootstrapBundleMismatch.into());
            }
        }
        let bundle = source.bundle();
        let manifest = source.manifest()?;
        let report = PairingBootstrapReport {
            account_id: manifest.id_body.account_id,
            manifest_id: manifest.manifest_id,
            device_id: source.transcript().offer.initiator_device_id,
            device_generation: source.transcript().offer.proposed_device_generation,
            authorization_operation_id: bundle.authorization_operation_id,
        };
        // A target that activated itself under this authorization holds its credentials: a
        // retry after a lost final close, or after a recovery elsewhere, is a delivered device.
        if source.target_activated(self.app.store())? {
            return Ok(report);
        }
        require_before_deadline(
            prepared.clock.now().monotonic_ms(),
            prepared.bootstrap_deadline_ms,
        )?;
        source.ensure_current_governance(self.app.store())?;
        let provider = CurrentPairingGovernanceProvider {
            source,
            store: self.app.store(),
            app: self.app,
            observed_now_ms: prepared.clock.now().wall_ms(),
        };
        let delivered = self
            .client
            .bootstrap(
                endpoint,
                destination,
                source.transcript(),
                session_secret,
                bundle,
                source.approver_encryption_key(),
                entropy,
                &provider,
            )
            .await;
        match delivered {
            Ok(()) => Ok(report),
            // The transport failed after this approver accepted the target's activation.
            Err(_) if source.target_activated(self.app.store())? => Ok(report),
            Err(error) => Err(error.into()),
        }
    }
}

fn admit_initial_route_cache(
    app: &HubApp,
    authorization: &QuarantinedDeviceAuthorization,
    observed_now_ms: u64,
) {
    let Some(route) = authorization.initial_route() else {
        return;
    };
    let Ok(authority) = authorization.governance().complete().authority_snapshot() else {
        return;
    };
    let _ = app
        .store()
        .device_routes()
        .admit(&authority, route, observed_now_ms);
}

impl AuthorizedPairingDevice {
    #[must_use]
    pub(crate) fn manifest(&self) -> &hub_core::manifest::DeviceManifest {
        self.authorization.manifest()
    }

    /// The normal approval report this authorization would have produced, without a bootstrap.
    #[must_use]
    pub(crate) fn bootstrap_report(&self) -> PairingBootstrapReport {
        PairingBootstrapReport {
            account_id: self.account_id(),
            manifest_id: self.manifest().manifest_id,
            device_id: self.device_id(),
            device_generation: self.device_generation(),
            authorization_operation_id: self.authorization.operation().unsigned.governance_op_id,
        }
    }

    /// Whether this ceremony added the pending authorization, rather than finding it.
    #[must_use]
    pub(crate) const fn created(&self) -> bool {
        self.created
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.authorization.manifest().id_body.account_id
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.transcript.offer.initiator_device_id
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn device_session_id(&self) -> hub_core::ids::PairingSessionId {
        self.transcript.offer.session_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.transcript.offer.proposed_device_generation
    }

    #[must_use]
    pub const fn view_refresh_degraded(&self) -> bool {
        self.view_refresh_degraded
    }
}

impl fmt::Debug for ReceivedPairingAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReceivedPairingAuthorization")
            .field("session_id", &self.transcript.offer.session_id)
            .field("device_id", &self.transcript.offer.initiator_device_id)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PreparedPairingAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedPairingAuthorization")
            .field("session_id", &self.transcript.offer.session_id)
            .field("state", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for AuthorizedPairingDevice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthorizedPairingDevice")
            .field("account_id", &self.account_id())
            .field("device_id", &self.device_id())
            .field("device_generation", &self.device_generation())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PreparedPairingBootstrapDelivery {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PreparedPairingBootstrapDelivery")
            .field("source", &self.source)
            .field("bootstrap_deadline_ms", &self.bootstrap_deadline_ms)
            .finish()
    }
}

/// What an abandoned-approval withdrawal found and did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AbandonedPairingWithdrawal {
    /// The generation was still pending and its authorization was revoked.
    Withdrawn,
    /// The joiner's activation won: the generation is active and the approval is a success.
    Activated,
    /// No pending generation of this call remained (already revoked, never created here).
    AlreadyRevoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairingGenerationState {
    Pending,
    Active,
    Revoked,
}

/// The current state of one exact device generation in the account's governance.
fn pairing_generation_state(
    store: &hub_store::Store,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<PairingGenerationState, PairingApprovalError> {
    let governance = load_current_governance(store, account_id)?;
    Ok(
        match governance
            .complete()
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == device_id)
            .and_then(|device| {
                device
                    .generations
                    .iter()
                    .find(|generation| generation.device_generation == device_generation)
            }) {
            Some(generation) if generation.active => PairingGenerationState::Active,
            Some(generation) if generation.pending => PairingGenerationState::Pending,
            _ => PairingGenerationState::Revoked,
        },
    )
}

/// Test-only failpoint: the next bootstrap for `session_id` fails before it dials the joiner.
#[cfg(all(test, windows))]
pub(crate) fn fail_bootstrap_for_test(session_id: hub_core::ids::PairingSessionId) {
    fail_bootstrap_after_for_test(session_id, || {});
}

/// Test-only failpoint: the bootstrap for `session_id` waits until the test releases it, then
/// fails. The wait is async, so the joiner's own recovery can run first.
#[cfg(all(test, windows))]
pub(crate) fn hold_bootstrap_for_test(
    session_id: hub_core::ids::PairingSessionId,
) -> tokio::sync::oneshot::Sender<()> {
    let (release, hold) = tokio::sync::oneshot::channel();
    held_bootstraps()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((session_id, hold));
    release
}

#[cfg(test)]
async fn wait_for_held_bootstrap_for_test(session_id: hub_core::ids::PairingSessionId) {
    let hold = {
        let mut held = held_bootstraps()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.iter()
            .position(|(session, _)| *session == session_id)
            .map(|index| held.remove(index).1)
    };
    if let Some(hold) = hold {
        let _ = hold.await;
    }
}

#[cfg(test)]
type HeldBootstrap = (
    hub_core::ids::PairingSessionId,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
fn held_bootstraps() -> &'static std::sync::Mutex<Vec<HeldBootstrap>> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<Vec<HeldBootstrap>>> =
        std::sync::OnceLock::new();
    HELD.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Test-only failpoint: the authorization/activation blocking task panics after the
/// authorization commit, before the bootstrap is prepared.
#[cfg(all(test, windows))]
pub(crate) fn fail_activation_after_authorization_for_test(
    session_id: hub_core::ids::PairingSessionId,
) {
    failed_activations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id);
}

#[cfg(test)]
pub(crate) fn take_failed_activation_for_test(session_id: hub_core::ids::PairingSessionId) -> bool {
    failed_activations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&session_id)
}

#[cfg(test)]
fn failed_activations()
-> &'static std::sync::Mutex<std::collections::BTreeSet<hub_core::ids::PairingSessionId>> {
    static FAILED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<hub_core::ids::PairingSessionId>>,
    > = std::sync::OnceLock::new();
    FAILED.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()))
}

/// Test-only failpoint with a step that runs first, for state that must change between
/// authorization and the failed bootstrap (an app-password root being closed).
#[cfg(all(test, windows))]
pub(crate) fn fail_bootstrap_after_for_test(
    session_id: hub_core::ids::PairingSessionId,
    before: impl FnOnce() + Send + 'static,
) {
    failed_bootstraps()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((session_id, Box::new(before)));
}

#[cfg(test)]
fn take_failed_bootstrap_for_test(session_id: hub_core::ids::PairingSessionId) -> bool {
    let mut failed = failed_bootstraps()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(index) = failed
        .iter()
        .position(|(session, _)| *session == session_id)
    {
        let (_, before) = failed.remove(index);
        before();
        return true;
    }
    false
}

#[cfg(test)]
type FailedBootstrap = (hub_core::ids::PairingSessionId, Box<dyn FnOnce() + Send>);

#[cfg(test)]
fn failed_bootstraps() -> &'static std::sync::Mutex<Vec<FailedBootstrap>> {
    static FAILED: std::sync::OnceLock<std::sync::Mutex<Vec<FailedBootstrap>>> =
        std::sync::OnceLock::new();
    FAILED.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn deadline(now_ms: u64, ttl_ms: u64) -> Result<u64, PairingApprovalError> {
    now_ms
        .checked_add(ttl_ms)
        .ok_or(PairingApprovalError::DeadlineOverflow)
}

fn require_before_deadline(now_ms: u64, deadline_ms: u64) -> Result<(), PairingApprovalError> {
    if now_ms >= deadline_ms {
        return Err(PairingApprovalError::Expired);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum PairingApprovalError {
    #[error("pairing code was already used")]
    CodeAlreadyUsed,
    /// The joining device's keystore refused to keep its keys (none, or locked).
    #[error("the joining device's keystore is unavailable or locked")]
    JoinerKeystoreUnavailable,
    #[error("pairing approval stage expired")]
    Expired,
    #[error("pairing approval deadline overflowed")]
    DeadlineOverflow,
    #[error(transparent)]
    Network(PairingClientError),
    #[error(transparent)]
    Comparison(#[from] crate::PairingComparisonError),
    #[error(transparent)]
    Authorization(#[from] PairingRootAuthorizationError),
    #[error(transparent)]
    Bootstrap(#[from] PairingBootstrapSourceError),
    #[error(transparent)]
    CurrentAuthority(#[from] crate::CurrentAccountAuthorityError),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
    #[error("withdrawing an abandoned pairing failed: {0}")]
    Withdraw(#[source] crate::DeviceManagementError),
}

impl From<PairingClientError> for PairingApprovalError {
    fn from(error: PairingClientError) -> Self {
        match error {
            // Another device of this account finished the session: the code is spent, not the
            // network's fault.
            PairingClientError::SessionFinished => Self::CodeAlreadyUsed,
            PairingClientError::JoinerKeystoreUnavailable => Self::JoinerKeystoreUnavailable,
            error => Self::Network(error),
        }
    }
}

#[cfg(test)]
mod tests;

mod withdrawal_journal;

/// Local debug diagnostics; never sent to the peer and never includes secret bootstrap bytes.
pub(crate) fn trace_pairing_activation(stage: &str, detail: impl std::fmt::Debug) {
    tracing::debug!(stage, ?detail, "pairing activation");
}
