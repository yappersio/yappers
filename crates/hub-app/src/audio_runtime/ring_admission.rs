//! DM call ring admission (`docs/design/dm-calls.md`): a DIRECT live-audio
//! session admitted before anyone answers it, against the accepted contact
//! and both devices' places in their accounts' current manifests, instead
//! of durable audio controls.
//!
//! The caller builds a ring's parameters from what it holds now: its own
//! current manifest and device, the callee's manifest from its HubCard, a
//! fresh random offer id and admission secret that only satisfy the
//! hello's shape, and the ring time as the accepted time. The callee admits
//! exactly those parameters when it derives the same from what it holds and
//! the ring time is within the allowed clock skew of its own clock.
//!
//! # Stale authority
//!
//! Either side may hold its authority behind the other's: a device back
//! after days offline holds an account view its own governance has moved
//! past, or a contact's manifest older than the one the contact rings with.
//! So a check that fails on a side a refresh may bring up to date
//! ([`RingStale`]) refreshes that side once -- this device's own authority
//! and view rebuilt from its stored governance, or the contact's manifest
//! refreshed over the account network -- and checks again, pausing between
//! checks, until it passes or the retry window ends: a few seconds, never
//! past the ring's own admission window ([`ring_retry_deadline_ms`]). A
//! refresh grants nothing itself: the ring is admitted only against the
//! exact current authority a later check reads. The callee's admission
//! ([`admit_ring_refreshing`]) and the caller's ring preparation
//! ([`prepare_ring`]) both run this way; the caller's later checks during
//! the handshake do not, since the parameters it offered are fixed by then.

use std::{future::Future, sync::Arc, time::Duration};

use hub_core::{
    audio::{
        AudioAdmissionSecret, AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind,
        AudioSessionContext, derive_audio_admission_capability_id,
    },
    audio_session::{
        AudioSessionHello, AudioSessionParameters, AudioSessionParticipantBinding,
        AudioSessionProof, AudioSessionRole as HandshakeRole, AudioSessionTranscript,
    },
    ids::{AccountId, AudioSessionId, CapabilityId, DeviceId, IrohEndpointId, PacketId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, AUDIO_AUTHORING_MAX_DURATION_MS, AUDIO_CHANNELS,
        AUDIO_FRAME_DURATION_MS, AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS,
        AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
    manifest::{ActiveDeviceEntry, DeviceManifest},
    wire::WireVersion,
};
use hub_crypto::{
    AudioSessionExporterSecret, DeviceKeyBundle, EntropySource, OsEntropy,
    create_audio_session_proof, verify_audio_session_proof,
};
use hub_net::{
    AuthenticatedTransportPeer, IrohEndpoint, endpoint_addr_from_id,
    live_audio::{AudioHandshakeError, AudioSessionInitiatorAuth},
};
use hub_store::PeerDestinationStoreError;
use tokio::time::Instant;

use super::{
    AudioRuntimeError, AuthorityBasis, HubAudioAuthority, HubAudioHandshakeAttempt,
    admission::{
        AdmissionError, current_local_authority, exact_active_device, require_accepted_contact,
    },
    fresh_nonce, fresh_transport_epoch, handshake_admission_error, runtime_time_ms, unix_time_ms,
};
use crate::HubApp;

/// How long a ring's admission keeps refreshing a stale authority and
/// checking it again before it refuses: a few seconds, well inside the
/// handshake's own timeout.
const RING_REFRESH_WINDOW_MS: u64 = 3_000;

/// The first pause between two checks of a ring's authority once its stale
/// side was refreshed; each later pause doubles it.
const RING_RECHECK_PAUSE: Duration = Duration::from_millis(100);

/// The side of a ring's authority this device may hold behind the other
/// side's (see the module doc's "Stale authority").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RingStale {
    /// Its own account's: no account view for the current evidence, a
    /// governance frontier the view's manifest does not name, or its own
    /// device or the contact missing from it.
    Local,
    /// The peer account's: its destination asks for a refresh or does not
    /// match its governance, or its manifest lacks the ringing device.
    Peer,
}

/// A ring's authority that did not load or check, with the side a refresh
/// may bring up to date; `None` when none would.
pub(super) struct RingLoadError<E> {
    pub(super) error: E,
    pub(super) stale: Option<RingStale>,
}

impl<E> RingLoadError<E> {
    const fn refused(error: E) -> Self {
        Self { error, stale: None }
    }

    fn map<F>(self, map: impl FnOnce(E) -> F) -> RingLoadError<F> {
        RingLoadError {
            error: map(self.error),
            stale: self.stale,
        }
    }
}

impl RingLoadError<AdmissionError> {
    /// `error` from `side`'s authority: stale when it is a change, never when
    /// the store could not be read.
    const fn on(side: RingStale, error: AdmissionError) -> Self {
        let stale = match error {
            AdmissionError::Changed => Some(side),
            AdmissionError::Unavailable => None,
        };
        Self { error, stale }
    }
}

/// The peer device of a ring, which a refresh of its account's manifest
/// asks first.
#[derive(Clone, Copy, Debug)]
pub(super) struct RingPeer {
    pub(super) account_id: AccountId,
    pub(super) device: (DeviceId, u32),
    /// The endpoint this device holds for that device, asked first; `None`
    /// when it holds none. Never one a hello claims (hostile audit of
    /// land/c2).
    pub(super) endpoint_id: Option<IrohEndpointId>,
}

/// What one refresh of a stale side did, for the refusal log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RefreshOutcome {
    Done,
    Skipped,
    Failed,
}

/// Brings a ring's stale authority up to date (see the module doc's "Stale
/// authority"). Each refresh only adopts authority its own path verifies:
/// the next check reads what it left.
pub(super) trait RingAuthorityRefresh: Sync {
    /// Rebuilds the local account's authority and view from its stored
    /// governance.
    fn refresh_local(&self) -> impl Future<Output = RefreshOutcome> + Send;

    /// Refreshes `peer`'s account manifest, asking `peer`'s device first.
    fn refresh_peer(&self, peer: RingPeer) -> impl Future<Output = RefreshOutcome> + Send;
}

/// [`RingAuthorityRefresh`] through this device's own paths: the local
/// account's authority, trusted manifest and view rebuilt as a pairing
/// does, and an accepted contact's manifest refreshed over the account
/// network's endpoint, as its manifest refresh routes do.
pub(super) struct AppRingRefresh {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    /// The account network's endpoint; `None` without one, when only the
    /// local refresh runs.
    endpoint: Option<IrohEndpoint>,
}

impl AppRingRefresh {
    pub(super) const fn new(
        app: Arc<HubApp>,
        local_account_id: AccountId,
        local_device: Arc<DeviceKeyBundle>,
        endpoint: Option<IrohEndpoint>,
    ) -> Self {
        Self {
            app,
            local_account_id,
            local_device,
            endpoint,
        }
    }
}

impl RingAuthorityRefresh for AppRingRefresh {
    fn refresh_local(&self) -> impl Future<Output = RefreshOutcome> + Send {
        let app = Arc::clone(&self.app);
        let account_id = self.local_account_id;
        async move {
            if !LOCAL_REFRESH_GATE.admit(account_id, std::time::Instant::now()) {
                return RefreshOutcome::Skipped;
            }
            let refreshed =
                tokio::task::spawn_blocking(move || refresh_local_authority(&app, account_id))
                    .await;
            match refreshed {
                Ok(true) => RefreshOutcome::Done,
                Ok(false) => RefreshOutcome::Failed,
                Err(_) => {
                    tracing::info!("ring admission: the own refresh task failed");
                    RefreshOutcome::Failed
                }
            }
        }
    }

    fn refresh_peer(&self, peer: RingPeer) -> impl Future<Output = RefreshOutcome> + Send {
        let app = Arc::clone(&self.app);
        let endpoint = self.endpoint.clone();
        let local_account_id = self.local_account_id;
        let local_device = Arc::clone(&self.local_device);
        async move {
            let Some(endpoint) = endpoint else {
                return RefreshOutcome::Skipped;
            };
            // Code review P5 #6: a contact ringing again and again with a manifest this device
            // does not know starts one network refresh per window, not one per ring.
            if !PEER_REFRESH_GATE.admit(peer.account_id, std::time::Instant::now()) {
                return RefreshOutcome::Skipped;
            }
            let preferred = peer
                .endpoint_id
                .and_then(|endpoint_id| endpoint_addr_from_id(endpoint_id).ok())
                .map(|destination| (peer.device.0, peer.device.1, destination));
            let refreshed = app
                .manifest_refresh()
                .refresh_accepted_contact_any_device(
                    &endpoint,
                    local_account_id,
                    &local_device,
                    peer.account_id,
                    preferred,
                    &mut OsEntropy,
                )
                .await;
            match refreshed {
                Ok(_) => RefreshOutcome::Done,
                Err(error) => {
                    tracing::info!(
                        peer = ?peer.account_id,
                        ?error,
                        "ring admission: refreshing the contact's authority failed"
                    );
                    RefreshOutcome::Failed
                }
            }
        }
    }
}

/// Rebuilds `account_id`'s current authority from its stored governance,
/// trusts its manifest and rebuilds its account view, as a pairing does;
/// each failure is logged and ends it.
fn refresh_local_authority(app: &HubApp, account_id: AccountId) -> bool {
    if let Err(error) = app.rebuild_current_account_authority(account_id) {
        tracing::info!(
            ?error,
            "ring admission: rebuilding the own authority failed"
        );
        return false;
    }
    let current = match app.current_manifest_authority(account_id) {
        Ok(current) => current,
        Err(error) => {
            tracing::info!(?error, "ring admission: the own authority is unreadable");
            return false;
        }
    };
    if let Err(error) =
        app.persist_validated_manifest(current.catalog(), current.manifest().manifest_id)
    {
        tracing::info!(?error, "ring admission: trusting the own manifest failed");
        return false;
    }
    let before = app
        .store()
        .account_views()
        .current_view(account_id)
        .ok()
        .flatten()
        .map(|view| view.state().view_root);
    match app.rebuild_account_view(account_id) {
        // Only a view that changed is news for the rest of the app.
        Ok(_)
            if before
                != app
                    .store()
                    .account_views()
                    .current_view(account_id)
                    .ok()
                    .flatten()
                    .map(|view| view.state().view_root) =>
        {
            app.notify_account_state_changed(account_id);
            true
        }
        Ok(_) => true,
        Err(error) => {
            tracing::info!(?error, "ring admission: rebuilding the own view failed");
            false
        }
    }
}

/// The least time between two own-authority rebuilds that rings ask for, across every ring of
/// this process: rings from many peers at once share one rebuild instead of each paying it.
const LOCAL_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

static LOCAL_REFRESH_GATE: RefreshGate = RefreshGate::new();

/// Peer-manifest refreshes that rings ask for, one per peer account per [`LOCAL_REFRESH_INTERVAL`].
static PEER_REFRESH_GATE: RefreshGate = RefreshGate::new();

/// Admits one refresh per account per [`LOCAL_REFRESH_INTERVAL`].
struct RefreshGate {
    last: std::sync::Mutex<std::collections::BTreeMap<AccountId, std::time::Instant>>,
}

impl RefreshGate {
    const fn new() -> Self {
        Self {
            last: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        }
    }

    fn admit(&self, account_id: AccountId, now: std::time::Instant) -> bool {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if last
            .get(&account_id)
            .is_some_and(|last| now.saturating_duration_since(*last) < LOCAL_REFRESH_INTERVAL)
        {
            return false;
        }
        last.retain(|_, at| now.saturating_duration_since(*at) < LOCAL_REFRESH_INTERVAL);
        last.insert(account_id, now);
        true
    }
}

/// When a ring stamped at `accepted_at_ms` stops refreshing and checking,
/// seen at `now_ms`: the retry window's end, or the ring's own admission
/// window's when that comes first.
fn ring_retry_deadline_ms(now_ms: u64, accepted_at_ms: u64) -> u64 {
    now_ms
        .saturating_add(RING_REFRESH_WINDOW_MS)
        .min(accepted_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS))
}

/// A ring check refused `error`; `stale` names the side still behind when it
/// could, and `refreshes` says what each refresh of a stale side did.
struct RingRefusal<E> {
    error: E,
    stale: Option<RingStale>,
    refreshes: Vec<(RingStale, RefreshOutcome)>,
}

/// Runs `check` until it passes, refreshing through `refresh` once each
/// stale side it fails on, then pausing between checks, until
/// `deadline_ms`, seen at `now_ms`; then `check`'s last error with what the
/// refreshes did (see the module doc's "Stale authority"). A failure no
/// refresh may help ends it at once.
async fn check_refreshing<T, E>(
    refresh: &impl RingAuthorityRefresh,
    peer: RingPeer,
    now_ms: u64,
    deadline_ms: u64,
    mut check: impl FnMut() -> Result<T, RingLoadError<E>>,
) -> Result<T, RingRefusal<E>> {
    let deadline = Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(now_ms));
    let mut refreshed: Vec<RingStale> = Vec::new();
    let mut refreshes: Vec<(RingStale, RefreshOutcome)> = Vec::new();
    let mut pause = RING_RECHECK_PAUSE;
    loop {
        let failed = match check() {
            Ok(checked) => return Ok(checked),
            Err(failed) => failed,
        };
        let Some(stale) = failed.stale else {
            return Err(RingRefusal {
                error: failed.error,
                stale: None,
                refreshes,
            });
        };
        let now = Instant::now();
        if now >= deadline {
            return Err(RingRefusal {
                error: failed.error,
                stale: Some(stale),
                refreshes,
            });
        }
        if refreshed.contains(&stale) {
            tokio::time::sleep_until((now + pause).min(deadline)).await;
            pause = pause.saturating_mul(2);
            continue;
        }
        refreshed.push(stale);
        tracing::debug!(?stale, "ring admission: refreshing a stale authority");
        let refreshing = async {
            match stale {
                RingStale::Local => refresh.refresh_local().await,
                RingStale::Peer => refresh.refresh_peer(peer).await,
            }
        };
        // A refresh cut off at the deadline still leaves one last check.
        let outcome = tokio::time::timeout_at(deadline, refreshing)
            .await
            .unwrap_or(RefreshOutcome::Failed);
        refreshes.push((stale, outcome));
    }
}

/// A ring's authority as one side holds it now.
pub(super) struct RingSnapshot {
    local_manifest: DeviceManifest,
    peer_manifest: DeviceManifest,
    local_entry: ActiveDeviceEntry,
    peer_entry: ActiveDeviceEntry,
}

impl RingSnapshot {
    fn authority(
        &self,
        app: Arc<HubApp>,
        local_account_id: AccountId,
        local_device: Arc<DeviceKeyBundle>,
    ) -> HubAudioAuthority {
        HubAudioAuthority {
            app,
            local_account_id,
            local_device,
            peer_account_id: self.peer_manifest.id_body.account_id,
            peer_device: self.peer_entry.clone(),
            basis: AuthorityBasis::Ring,
        }
    }

    const fn local(&self) -> (&DeviceManifest, &ActiveDeviceEntry) {
        (&self.local_manifest, &self.local_entry)
    }

    const fn peer(&self) -> (&DeviceManifest, &ActiveDeviceEntry) {
        (&self.peer_manifest, &self.peer_entry)
    }

    /// The peer device still holds the keys and endpoint `accepted` names.
    pub(super) fn keeps_peer_device(&self, accepted: &ActiveDeviceEntry) -> bool {
        self.peer_entry.signing_public_key == accepted.signing_public_key
            && self.peer_entry.encryption_public_key == accepted.encryption_public_key
            && self.peer_entry.iroh_endpoint_id == accepted.iroh_endpoint_id
    }
}

/// Loads a ring's authority: the peer is an accepted contact, this device is
/// active with its own keys in the local account's current manifest, and the
/// peer device is active in the peer account's current manifest, as its
/// HubCard carries it. Fails with the side a refresh may bring up to date
/// (see the module doc's "Stale authority").
pub(super) fn load_ring_snapshot(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
) -> Result<RingSnapshot, RingLoadError<AdmissionError>> {
    let local = |error| RingLoadError::on(RingStale::Local, error);
    let (local_view, local_manifest) =
        current_local_authority(app, local_account_id).map_err(local)?;
    // A caller who is not an accepted contact is refused, not stale: the view was just
    // read current, and rebuilding it for a stranger's ring would only amplify the ring.
    require_accepted_contact(&local_view, peer_account_id).map_err(RingLoadError::refused)?;
    let local_entry = exact_active_device(
        &local_manifest,
        participant(
            &local_manifest,
            local_device.device_id(),
            local_device.generation(),
        ),
    )
    .map_err(local)?;
    if local_entry.signing_public_key != local_device.signing_key().public_key()
        || local_entry.encryption_public_key != local_device.encryption_key().public_key()
    {
        return Err(local(AdmissionError::Changed));
    }
    let peer_authority = app
        .store()
        .peer_destinations()
        .prepare_current_device(
            local_account_id,
            peer_account_id,
            hub_store::DeviceRouteSelector {
                account_id: peer_account_id,
                device_id: peer_device.0,
                device_generation: peer_device.1,
            },
        )
        .map_err(peer_destination_error)?;
    let peer_manifest = peer_authority.manifest().clone();
    if peer_manifest.id_body.account_id != peer_account_id {
        return Err(RingLoadError::refused(AdmissionError::Changed));
    }
    let peer_entry = exact_active_device(
        &peer_manifest,
        participant(&peer_manifest, peer_device.0, peer_device.1),
    )
    .map_err(|error| RingLoadError::on(RingStale::Peer, error))?;
    Ok(RingSnapshot {
        local_manifest,
        peer_manifest,
        local_entry,
        peer_entry,
    })
}

/// A peer destination that does not prepare: stale on the peer's side when
/// its authority needs a refresh or does not match its card, refused when
/// the store failed.
fn peer_destination_error(error: PeerDestinationStoreError) -> RingLoadError<AdmissionError> {
    use PeerDestinationStoreError as Store;
    let stale = match error {
        Store::CurrentCardUnavailable
        | Store::RequiredCardNotCurrent
        | Store::CurrentAuthorityUnavailable
        | Store::RefreshRequired
        | Store::AuthorityMismatch
        | Store::SignerNotActive
        | Store::PreparedStateChanged => Some(RingStale::Peer),
        Store::Store(_)
        | Store::HubCard(_)
        | Store::PeerGovernance(_)
        | Store::Crypto(_)
        | Store::Canonical(_)
        | Store::DeviceRoute(_)
        | Store::InvalidScope
        | Store::InvalidPreparedAuthority => None,
    };
    RingLoadError {
        error: AdmissionError::Changed,
        stale,
    }
}

/// Why a DM call cannot ring a peer account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RingTargetsError {
    /// The peer is no accepted contact, or the local authority is not current.
    NotAContact,
    /// The store could not be read.
    Unavailable,
}

/// Fresh call-level authority, shared by ringing and connected calls. Only a
/// proved local private-policy block gets a specific block explanation.
pub(crate) fn dm_call_current_authority(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    peer_account_id: AccountId,
) -> Result<(), crate::dm_call::DmCallEndReason> {
    use crate::dm_call::DmCallEndReason as Reason;
    let identity = app
        .store()
        .local_identity()
        .map_err(|_| Reason::AuthorityChanged)?
        .ok_or(Reason::AuthorityChanged)?;
    if identity.account_id() != local_account_id
        || identity.device_id() != local_device.device_id()
        || identity.device_generation() != local_device.generation()
    {
        return Err(Reason::AuthorityChanged);
    }
    let (view, manifest) =
        current_local_authority(app, local_account_id).map_err(|_| Reason::AuthorityChanged)?;
    if app
        .account_block(local_account_id, peer_account_id)
        .map_err(|_| Reason::AuthorityChanged)?
        .is_some()
    {
        return Err(Reason::BlockedLocally);
    }
    require_accepted_contact(&view, peer_account_id).map_err(|_| Reason::ContactEnded)?;
    let entry = exact_active_device(
        &manifest,
        participant(
            &manifest,
            local_device.device_id(),
            local_device.generation(),
        ),
    )
    .map_err(|_| Reason::AuthorityChanged)?;
    if entry.signing_public_key != local_device.signing_key().public_key()
        || entry.encryption_public_key != local_device.encryption_key().public_key()
    {
        return Err(Reason::AuthorityChanged);
    }
    Ok(())
}

/// The devices a DM call to `peer_account_id` rings: every active device of
/// the peer account's current manifest, while it is an accepted contact.
pub(crate) fn dm_call_ring_targets(
    app: &HubApp,
    local_account_id: AccountId,
    peer_account_id: AccountId,
) -> Result<Vec<ActiveDeviceEntry>, RingTargetsError> {
    let targets_error = |error| match error {
        AdmissionError::Unavailable => RingTargetsError::Unavailable,
        AdmissionError::Changed => RingTargetsError::NotAContact,
    };
    let (local_view, _) = current_local_authority(app, local_account_id).map_err(targets_error)?;
    require_accepted_contact(&local_view, peer_account_id).map_err(targets_error)?;
    let authority = app
        .store()
        .peer_destinations()
        .prepare_current(local_account_id, peer_account_id, None)
        .map_err(|_| RingTargetsError::Unavailable)?;
    let manifest = authority.manifest();
    if manifest.id_body.account_id != peer_account_id {
        return Err(RingTargetsError::NotAContact);
    }
    Ok(manifest.id_body.active_devices.as_slice().to_vec())
}

/// One ring to one peer device, ready to dial: the initiator hello, this
/// device's endpoint id and the handshake's authorization.
pub(crate) struct PreparedRing {
    pub(crate) hello: AudioSessionHello,
    pub(crate) local_endpoint_id: IrohEndpointId,
    pub(crate) authorization: RingInitiatorAuthService,
}

/// Prepares the ring of call `call_id` to `peer_device`, one active device of
/// `peer_account_id`, from `endpoint`, the account network's (see the
/// module doc). A stale side of its authority is refreshed first (see the
/// module doc's "Stale authority"), so the parameters are fixed only once
/// they derive from what this device holds current.
#[expect(
    clippy::too_many_arguments,
    reason = "Ring preparation binds the current account, peer selector and requested media before dialing."
)]
pub(crate) async fn prepare_ring(
    app: Arc<HubApp>,
    endpoint: &IrohEndpoint,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    call_id: AudioSessionId,
    peer_account_id: AccountId,
    peer_device: &ActiveDeviceEntry,
    video: bool,
) -> Result<PreparedRing, AudioRuntimeError> {
    let peer = RingPeer {
        account_id: peer_account_id,
        device: (peer_device.device_id, peer_device.device_generation),
        endpoint_id: Some(peer_device.iroh_endpoint_id),
    };
    let peer_device = peer.device;
    let refresh = AppRingRefresh::new(
        Arc::clone(&app),
        local_account_id,
        Arc::clone(&local_device),
        Some(endpoint.clone()),
    );
    let started_ms = runtime_time_ms()?;
    let snapshot = check_refreshing(
        &refresh,
        peer,
        started_ms,
        ring_retry_deadline_ms(started_ms, started_ms),
        || {
            load_ring_snapshot(
                &app,
                local_account_id,
                &local_device,
                peer_account_id,
                peer_device,
            )
        },
    )
    .await
    .map_err(|refused| refused.error)?;
    let now_ms = runtime_time_ms()?;
    let admission_secret = AudioAdmissionSecret::from_bytes(fresh_secret()?);
    let terms = RingTerms {
        call_id,
        offer_packet_id: PacketId::from_bytes(fresh_secret()?),
        admission_capability_id: derive_audio_admission_capability_id(&admission_secret),
        transport_epoch: fresh_transport_epoch(&mut OsEntropy)?,
        accepted_at_ms: now_ms,
        max_duration_ms: AUDIO_AUTHORING_MAX_DURATION_MS,
    };
    let parameters = ring_parameters(snapshot.local(), snapshot.peer(), terms)
        .ok_or(AudioRuntimeError::ClockUnavailable)?;
    let hello = AudioSessionHello {
        ext: hub_core::audio_session::AudioSessionHelloExtensions {
            video: video.then_some(()),
            ..Default::default()
        },
        version: WireVersion::new(),
        role: HandshakeRole::INITIATOR,
        parameters,
        connection_nonce: fresh_nonce(&mut OsEntropy)?,
    };
    Ok(PreparedRing {
        hello,
        local_endpoint_id: snapshot.local_entry.iroh_endpoint_id,
        authorization: RingInitiatorAuthService {
            app,
            local_account_id,
            local_device,
            peer_account_id,
            peer_device,
            parameters,
            admission_secret,
        },
    })
}

/// Logs why this device refused an incoming ring, and hands the error on.
fn refused_ring(
    error: AudioHandshakeError,
    stale: Option<RingStale>,
    refreshes: &[(RingStale, RefreshOutcome)],
) -> AudioHandshakeError {
    tracing::info!(%error, ?stale, ?refreshes, "ring admission: refused an incoming ring");
    error
}

/// Admits a ring's `parameters` on the callee: they name this device as the
/// answerer and one device of an accepted contact as the offerer, exactly as
/// this device holds both now, and were stamped within the allowed clock
/// skew of its own clock.
pub(super) fn admit_ring(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    parameters: AudioSessionParameters,
) -> Result<RingSnapshot, AudioHandshakeError> {
    check_ring(app, local_account_id, local_device, parameters)
        .map_err(|failed| refused_ring(failed.error, failed.stale, &[]))
}

/// [`admit_ring`], refreshing through `refresh` a side it fails on as stale
/// and checking again until the retry window ends (see the module doc's
/// "Stale authority").
pub(super) async fn admit_ring_refreshing(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    transport_endpoint: IrohEndpointId,
    parameters: AudioSessionParameters,
    refresh: &impl RingAuthorityRefresh,
) -> Result<RingSnapshot, AudioHandshakeError> {
    // Hostile audit of land/c2: a hello from a transport endpoint other than
    // the offerer endpoint it claims is refused before anything is refreshed
    // or dialled, and a refresh dials only an endpoint this device stored for
    // the named device, never the hello's.
    if transport_endpoint != parameters.offerer.endpoint_id {
        let error = AudioHandshakeError::EndpointOrRoleMismatch;
        return Err(refused_ring(error, None, &[]));
    }
    let offerer = parameters.context.offerer;
    let peer = RingPeer {
        account_id: offerer.account_id,
        device: (offerer.device_id, offerer.device_generation),
        endpoint_id: stored_device_endpoint(
            app,
            local_account_id,
            offerer.account_id,
            (offerer.device_id, offerer.device_generation),
        ),
    };
    let now_ms = unix_time_ms().map_err(|error| refused_ring(error, None, &[]))?;
    check_refreshing(
        refresh,
        peer,
        now_ms,
        ring_retry_deadline_ms(now_ms, parameters.accepted_at_ms),
        || check_ring(app, local_account_id, local_device, parameters),
    )
    .await
    .map_err(|refused| refused_ring(refused.error, refused.stale, &refused.refreshes))
}

/// The endpoint of `peer_account_id`'s device `device` in the manifest this
/// device holds for that account, if it holds one listing it.
fn stored_device_endpoint(
    app: &HubApp,
    local_account_id: AccountId,
    peer_account_id: AccountId,
    device: (DeviceId, u32),
) -> Option<IrohEndpointId> {
    let (_, guard) = app
        .store()
        .peer_governance()
        .snapshot_with_guard(local_account_id, peer_account_id)
        .ok()?;
    guard
        .current_manifest()?
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device.0 && entry.device_generation == device.1)
        .map(|entry| entry.iroh_endpoint_id)
}

/// One check of [`admit_ring`]: parameters naming a manifest other than the
/// one this device holds are stale on that manifest's side.
fn check_ring(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    parameters: AudioSessionParameters,
) -> Result<RingSnapshot, RingLoadError<AudioHandshakeError>> {
    let offerer = parameters.context.offerer;
    if parameters.context.answerer.account_id != local_account_id {
        return Err(RingLoadError::refused(
            AudioHandshakeError::EndpointOrRoleMismatch,
        ));
    }
    let now_ms = unix_time_ms().map_err(RingLoadError::refused)?;
    if now_ms.abs_diff(parameters.accepted_at_ms) > ALLOWED_CLOCK_SKEW_MS {
        return Err(RingLoadError::refused(AudioHandshakeError::Rejected(
            "ring time is outside the clock skew",
        )));
    }
    let snapshot = load_ring_snapshot(
        app,
        local_account_id,
        local_device,
        offerer.account_id,
        (offerer.device_id, offerer.device_generation),
    )
    .map_err(|failed| failed.map(handshake_admission_error))?;
    if ring_parameters(snapshot.peer(), snapshot.local(), RingTerms::of(parameters))
        != Some(parameters)
    {
        let stale = if offerer.manifest_id != snapshot.peer_manifest.manifest_id {
            Some(RingStale::Peer)
        } else if parameters.context.answerer.manifest_id != snapshot.local_manifest.manifest_id {
            Some(RingStale::Local)
        } else {
            None
        };
        return Err(RingLoadError {
            error: AudioHandshakeError::Rejected("audio session mismatch"),
            stale,
        });
    }
    Ok(snapshot)
}

/// The responder hello and handshake attempt of a ring admitted with its
/// stale sides refreshed: this device's own authority, and the caller's
/// manifest over `endpoint`, the account network's, when there is one.
pub(super) async fn ring_responder(
    app: Arc<HubApp>,
    endpoint: Option<IrohEndpoint>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer: AuthenticatedTransportPeer,
    initiator: &AudioSessionHello,
) -> Result<(AudioSessionHello, HubAudioHandshakeAttempt), AudioHandshakeError> {
    let refresh = AppRingRefresh::new(
        Arc::clone(&app),
        local_account_id,
        Arc::clone(&local_device),
        endpoint,
    );
    let snapshot = admit_ring_refreshing(
        &app,
        local_account_id,
        &local_device,
        peer.endpoint_id(),
        initiator.parameters,
        &refresh,
    )
    .await?;
    if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
        let error = AudioHandshakeError::EndpointOrRoleMismatch;
        return Err(refused_ring(error, None, &[]));
    }
    let responder = AudioSessionHello {
        ext: Default::default(),
        version: WireVersion::new(),
        role: HandshakeRole::RESPONDER,
        parameters: initiator.parameters,
        connection_nonce: fresh_nonce(&mut OsEntropy).map_err(|_| {
            let error = AudioHandshakeError::Rejected("entropy unavailable");
            refused_ring(error, None, &[])
        })?,
    };
    let authority = snapshot.authority(app, local_account_id, local_device);
    Ok((
        responder,
        HubAudioHandshakeAttempt {
            authority,
            // check_ring accepts this timestamp through the inclusive clock-skew boundary.
            replay_deadline_ms: initiator
                .parameters
                .accepted_at_ms
                .saturating_add(ALLOWED_CLOCK_SKEW_MS),
        },
    ))
}

/// This device's responder proof of an admitted ring.
pub(super) fn prove_ring_responder(
    app: &HubApp,
    local_account_id: AccountId,
    local_device: &DeviceKeyBundle,
    transcript: &AudioSessionTranscript,
    exporter: &AudioSessionExporterSecret,
) -> Result<AudioSessionProof, AudioHandshakeError> {
    let parameters = transcript.hello_transcript.initiator_hello.parameters;
    let snapshot = admit_ring(app, local_account_id, local_device, parameters)?;
    create_audio_session_proof(
        local_device,
        &snapshot.local_manifest,
        parameters,
        transcript,
        HandshakeRole::RESPONDER,
        exporter,
        None,
    )
    .map_err(|_| {
        let error = AudioHandshakeError::InvalidProof;
        refused_ring(error, None, &[])
    })
}

/// Verifies the caller's proof of an admitted ring and grants the session.
pub(super) fn authorize_ring_initiator(
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer: AuthenticatedTransportPeer,
    transcript: &AudioSessionTranscript,
    exporter: &AudioSessionExporterSecret,
    proof: &AudioSessionProof,
) -> Result<HubAudioAuthority, AudioHandshakeError> {
    let parameters = transcript.hello_transcript.initiator_hello.parameters;
    let snapshot = admit_ring(&app, local_account_id, &local_device, parameters)?;
    let refuse = |error: AudioHandshakeError| refused_ring(error, None, &[]);
    if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
        return Err(refuse(AudioHandshakeError::EndpointOrRoleMismatch));
    }
    verify_audio_session_proof(
        parameters,
        transcript,
        HandshakeRole::INITIATOR,
        exporter,
        &snapshot.peer_manifest,
        proof,
    )
    .map_err(|_| refuse(AudioHandshakeError::InvalidProof))?;
    let secret = proof
        .unsigned
        .admission_secret
        .as_ref()
        .ok_or_else(|| refuse(AudioHandshakeError::InvalidProof))?;
    if derive_audio_admission_capability_id(secret) != parameters.admission_capability_id {
        return Err(refuse(AudioHandshakeError::InvalidProof));
    }
    Ok(snapshot.authority(app, local_account_id, local_device))
}

/// The caller's side of one ring's handshake (see the module doc).
pub(crate) struct RingInitiatorAuthService {
    app: Arc<HubApp>,
    local_account_id: AccountId,
    local_device: Arc<DeviceKeyBundle>,
    peer_account_id: AccountId,
    peer_device: (DeviceId, u32),
    parameters: AudioSessionParameters,
    admission_secret: AudioAdmissionSecret,
}

impl RingInitiatorAuthService {
    /// The ring's authority now, which must still derive exactly the
    /// parameters this ring offered.
    fn current(
        &self,
        parameters: AudioSessionParameters,
    ) -> Result<RingSnapshot, AudioHandshakeError> {
        if parameters != self.parameters {
            return Err(AudioHandshakeError::Rejected("audio session changed"));
        }
        let snapshot = load_ring_snapshot(
            &self.app,
            self.local_account_id,
            &self.local_device,
            self.peer_account_id,
            self.peer_device,
        )
        .map_err(|failed| handshake_admission_error(failed.error))?;
        if ring_parameters(snapshot.local(), snapshot.peer(), RingTerms::of(parameters))
            != Some(parameters)
        {
            return Err(AudioHandshakeError::Rejected("audio authority changed"));
        }
        Ok(snapshot)
    }

    fn authority(&self, snapshot: &RingSnapshot) -> HubAudioAuthority {
        snapshot.authority(
            Arc::clone(&self.app),
            self.local_account_id,
            Arc::clone(&self.local_device),
        )
    }
}

impl AudioSessionInitiatorAuth for RingInitiatorAuthService {
    type Authorization = HubAudioAuthority;
    type Attempt = HubAudioHandshakeAttempt;

    async fn begin_initiator(
        &self,
        initiator: &AudioSessionHello,
    ) -> Result<Self::Attempt, AudioHandshakeError> {
        let snapshot = self.current(initiator.parameters)?;
        Ok(HubAudioHandshakeAttempt {
            replay_deadline_ms: initiator.parameters.absolute_deadline_ms,
            authority: self.authority(&snapshot),
        })
    }

    async fn authorize_responder(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
        proof: &AudioSessionProof,
    ) -> Result<Self::Authorization, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        let snapshot = self.current(parameters)?;
        if peer.endpoint_id() != snapshot.peer_entry.iroh_endpoint_id {
            return Err(AudioHandshakeError::EndpointOrRoleMismatch);
        }
        verify_audio_session_proof(
            parameters,
            transcript,
            HandshakeRole::RESPONDER,
            exporter,
            &snapshot.peer_manifest,
            proof,
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)?;
        Ok(self.authority(&snapshot))
    }

    async fn prove_initiator(
        &self,
        transcript: &AudioSessionTranscript,
        exporter: &AudioSessionExporterSecret,
    ) -> Result<AudioSessionProof, AudioHandshakeError> {
        let parameters = transcript.hello_transcript.initiator_hello.parameters;
        let snapshot = self.current(parameters)?;
        create_audio_session_proof(
            &self.local_device,
            &snapshot.local_manifest,
            parameters,
            transcript,
            HandshakeRole::INITIATOR,
            exporter,
            Some(&self.admission_secret),
        )
        .map_err(|_| AudioHandshakeError::InvalidProof)
    }
}

/// What a ring's caller chooses; every other parameter follows from the two
/// devices and the fixed DM call terms.
#[derive(Clone, Copy)]
struct RingTerms {
    call_id: AudioSessionId,
    offer_packet_id: PacketId,
    admission_capability_id: CapabilityId,
    transport_epoch: u32,
    accepted_at_ms: u64,
    max_duration_ms: u64,
}

impl RingTerms {
    const fn of(parameters: AudioSessionParameters) -> Self {
        Self {
            call_id: parameters.context.session_id,
            offer_packet_id: parameters.offer_packet_id,
            admission_capability_id: parameters.admission_capability_id,
            transport_epoch: parameters.transport_epoch,
            accepted_at_ms: parameters.accepted_at_ms,
            max_duration_ms: parameters.context.max_duration_ms,
        }
    }
}

/// A ring's parameters from `offerer` to `answerer` under `terms`: a DIRECT
/// session at the default bitrate and the longest duration a call may last.
/// `None` when the deadline overflows.
fn ring_parameters(
    offerer: (&DeviceManifest, &ActiveDeviceEntry),
    answerer: (&DeviceManifest, &ActiveDeviceEntry),
    terms: RingTerms,
) -> Option<AudioSessionParameters> {
    if terms.max_duration_ms == 0 || terms.max_duration_ms > AUDIO_MAX_DURATION_MS {
        return None;
    }
    let offerer_participant =
        participant(offerer.0, offerer.1.device_id, offerer.1.device_generation);
    let answerer_participant = participant(
        answerer.0,
        answerer.1.device_id,
        answerer.1.device_generation,
    );
    Some(AudioSessionParameters {
        context: AudioSessionContext {
            session_id: terms.call_id,
            offerer: offerer_participant,
            answerer: answerer_participant,
            scope: AudioScope {
                kind: AudioScopeKind::DIRECT,
                room_id: None,
                room_authority: None,
            },
            codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            channels: AUDIO_CHANNELS,
            sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
            frame_duration_ms: AUDIO_FRAME_DURATION_MS,
            min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
            max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
            max_duration_ms: terms.max_duration_ms,
        },
        offer_packet_id: terms.offer_packet_id,
        admission_capability_id: terms.admission_capability_id,
        offerer: AudioSessionParticipantBinding {
            participant: offerer_participant,
            endpoint_id: offerer.1.iroh_endpoint_id,
        },
        answerer: AudioSessionParticipantBinding {
            participant: answerer_participant,
            endpoint_id: answerer.1.iroh_endpoint_id,
        },
        // Part of the accepted terms both ends recompute (ADR 0030, amendment 2026-12-03).
        selected_bitrate_bps: hub_audio::DIRECT_INITIAL_BITRATE_BPS,
        transport_epoch: terms.transport_epoch,
        accepted_at_ms: terms.accepted_at_ms,
        absolute_deadline_ms: terms.accepted_at_ms.checked_add(terms.max_duration_ms)?,
    })
}

fn participant(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> AudioParticipant {
    AudioParticipant {
        account_id: manifest.id_body.account_id,
        device_id,
        device_generation,
        manifest_id: manifest.manifest_id,
    }
}

/// 32 fresh random bytes, never all zero.
fn fresh_secret() -> Result<[u8; 32], AudioRuntimeError> {
    let mut bytes = [0_u8; 32];
    OsEntropy.fill(&mut bytes)?;
    if bytes.iter().all(|byte| *byte == 0) {
        return Err(AudioRuntimeError::InvalidEntropy);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
