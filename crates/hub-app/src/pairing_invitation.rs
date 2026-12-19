//! #79: the existing device's shown `hubjoin:` code and its X0 state machine.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_core::{
    ids::{IrohEndpointId, PairingSessionId},
    limits::{
        ALLOWED_CLOCK_SKEW_MS, PAIRING_INVITATION_OFFER_ATTEMPTS, PAIRING_SESSION_CONTROL_TTL_MS,
    },
    pairing::{
        PairingInvitation, PairingInvitationAccepted, PairingInvitationOffer, PairingQrPayload,
        PairingSessionOffer, PairingSessionSecret, PairingShapeError,
    },
    wire::PairingMode,
};
use hub_crypto::{EntropyError, EntropySource};
use hub_net::{
    AuthenticatedTransportPeer, EndpointMode, PairingInvitationService, PairingServiceError,
};
use zeroize::Zeroizing;

use crate::pairing_service::{PairingClock, SystemPairingClock};

/// Why an invitation code stopped being usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingInvitationEnd {
    Cancelled,
    Expired,
    Rejected,
    Replaced,
    /// The new device's clock is more than the allowed skew away from this device's.
    ClockSkew,
}

/// Which kind of code started an approval.
#[derive(Clone, Debug)]
pub enum PairingOrigin {
    /// The existing device scanned or pasted a `hubpair:` code.
    ScannedOffer,
    /// The existing device showed a `hubjoin:` code and the joiner's X0 claimed it.
    OwnInvitation(PairingInvitationHandle),
}

impl PairingOrigin {
    #[must_use]
    pub const fn expected_mode(&self) -> PairingMode {
        match self {
            Self::ScannedOffer => PairingMode::QR,
            Self::OwnInvitation(_) => PairingMode::INVITATION,
        }
    }

    #[must_use]
    pub(crate) fn invitation(&self) -> Option<&PairingInvitationHandle> {
        match self {
            Self::ScannedOffer => None,
            Self::OwnInvitation(handle) => Some(handle),
        }
    }
}

/// The in-memory code the person is shown.
pub struct OpenPairingInvitation {
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    code: Zeroizing<String>,
    pub handle: PairingInvitationHandle,
}

impl OpenPairingInvitation {
    #[must_use]
    pub fn code(&self) -> &str {
        self.code.as_str()
    }
}

impl fmt::Debug for OpenPairingInvitation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OpenPairingInvitation")
            .field("session_id", &"[REDACTED]")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("code", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// A claim the approving person may still be told about. It owns the only copy of the code's
/// secret once the registry hands it over.
pub struct ClaimedPairingInvitation {
    qr: PairingQrPayload,
    offer: PairingSessionOffer,
}

impl ClaimedPairingInvitation {
    /// The normal forward approval payload, built in memory only.
    #[must_use]
    pub const fn qr(&self) -> &PairingQrPayload {
        &self.qr
    }

    #[must_use]
    pub const fn offer(&self) -> &PairingSessionOffer {
        &self.offer
    }
}

impl fmt::Debug for ClaimedPairingInvitation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClaimedPairingInvitation")
            .field("qr", &self.qr)
            .finish_non_exhaustive()
    }
}

/// Cloneable access to one open or claimed code.
#[derive(Clone)]
pub struct PairingInvitationHandle {
    registry: Arc<PairingInvitationRegistry>,
    session_id: PairingSessionId,
    notify: Arc<tokio::sync::Notify>,
}

impl PairingInvitationHandle {
    #[must_use]
    pub const fn session_id(&self) -> PairingSessionId {
        self.session_id
    }

    /// Waits until the first valid X0 claims this code. Pending forever once confirmed.
    pub async fn claimed(&self) -> Result<ClaimedPairingInvitation, PairingInvitationEnd> {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            // Registered before the state read, so a `notify_waiters` between the two is
            // never lost.
            notified.as_mut().enable();
            if let Some(claimed) = self.registry.claimed(self.session_id) {
                return Ok(claimed);
            }
            if let Some(end) = self.registry.end_reason(self.session_id) {
                return Err(end);
            }
            match self.registry.shown_remaining_ms(self.session_id) {
                // The registry has no timer of its own: an unclaimed code ends here at its
                // own deadline even when no X0 ever arrives.
                Some(remaining) => {
                    tokio::select! {
                        () = &mut notified => {}
                        () = tokio::time::sleep(Duration::from_millis(remaining)) => {
                            self.registry.expire_if_due(self.session_id);
                        }
                    }
                }
                None => notified.await,
            }
        }
    }

    /// Waits until this code stops being usable. Pending forever once confirmed.
    pub async fn ended(&self) -> PairingInvitationEnd {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(end) = self.registry.end_reason(self.session_id) {
                return end;
            }
            if self.registry.is_confirmed(self.session_id) {
                return std::future::pending().await;
            }
            match self.registry.shown_remaining_ms(self.session_id) {
                Some(remaining) => {
                    tokio::select! {
                        () = &mut notified => {}
                        () = tokio::time::sleep(Duration::from_millis(remaining)) => {
                            self.registry.expire_if_due(self.session_id);
                        }
                    }
                }
                None => notified.await,
            }
        }
    }

    pub fn cancel(&self) {
        self.registry
            .end(self.session_id, PairingInvitationEnd::Cancelled);
    }

    /// The locked approval's one check before it requests authorization; `false` means the
    /// code ended in the gap and the joiner must be told with close code 3.
    pub(crate) fn mark_confirmed(&self) -> bool {
        self.registry.mark_confirmed(self.session_id)
    }

    /// The reason this code ended, when it did.
    #[must_use]
    pub fn end_reason(&self) -> Option<PairingInvitationEnd> {
        self.registry.end_reason(self.session_id)
    }

    /// Ends the code as `Rejected` after a failed approval. A confirmed code keeps the
    /// session; [`PairingInvitationRegistry::finish`] moves it to the terminal set.
    pub(crate) fn reject(&self) {
        self.registry
            .end(self.session_id, PairingInvitationEnd::Rejected);
    }

    /// Moves a finished approval's session id to the terminal set, whatever its outcome.
    pub(crate) fn finish(&self) {
        self.registry.finish(self.session_id);
    }
}

impl fmt::Debug for PairingInvitationHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingInvitationHandle")
            .field("session_id", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InvitationState {
    Shown,
    Claimed,
    Confirmed,
}

struct LiveInvitation {
    invitation: PairingInvitation,
    local_deadline_ms: u64,
    state: InvitationState,
    qr: Option<PairingQrPayload>,
    offer: Option<PairingSessionOffer>,
    joiner_endpoint_id: Option<IrohEndpointId>,
    failed_offers: u8,
    notify: Arc<tokio::sync::Notify>,
}

struct RegistryInner {
    live: Option<LiveInvitation>,
    /// Ended session ids and why, kept until their monotonic deadline.
    terminal: BTreeMap<PairingSessionId, (u64, PairingInvitationEnd)>,
}

/// One live code per device, in memory only. Owned by the running account runtime.
pub struct PairingInvitationRegistry {
    inner: Mutex<RegistryInner>,
    clock: Arc<dyn PairingClock>,
    mode: EndpointMode,
    local_endpoint_id: IrohEndpointId,
}

impl PairingInvitationRegistry {
    #[must_use]
    pub fn new(mode: EndpointMode, local_endpoint_id: IrohEndpointId) -> Self {
        Self::with_clock(mode, local_endpoint_id, Arc::new(SystemPairingClock::new()))
    }

    #[must_use]
    pub fn with_clock(
        mode: EndpointMode,
        local_endpoint_id: IrohEndpointId,
        clock: Arc<dyn PairingClock>,
    ) -> Self {
        Self {
            inner: Mutex::new(RegistryInner {
                live: None,
                terminal: BTreeMap::new(),
            }),
            clock,
            mode,
            local_endpoint_id,
        }
    }

    /// Opens a new code; an earlier live one ends as replaced.
    pub fn open(
        self: &Arc<Self>,
        invitation: PairingInvitation,
        code: Zeroizing<String>,
    ) -> Result<OpenPairingInvitation, PairingInvitationError> {
        invitation.validate_shape()?;
        let now_monotonic_ms = self.clock.now().monotonic_ms();
        let mut inner = self.lock();
        prune(&mut inner, now_monotonic_ms);
        self.end_locked(&mut inner, PairingInvitationEnd::Replaced, now_monotonic_ms);
        let notify = Arc::new(tokio::sync::Notify::new());
        let session_id = invitation.session_id;
        let expires_at_ms = invitation.expires_at_ms;
        inner.live = Some(LiveInvitation {
            invitation,
            local_deadline_ms: now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
            state: InvitationState::Shown,
            qr: None,
            offer: None,
            joiner_endpoint_id: None,
            failed_offers: 0,
            notify: Arc::clone(&notify),
        });
        Ok(OpenPairingInvitation {
            session_id,
            expires_at_ms,
            code,
            handle: PairingInvitationHandle {
                registry: Arc::clone(self),
                session_id,
                notify,
            },
        })
    }
}

impl fmt::Debug for PairingInvitationRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingInvitationRegistry")
            .field("live", &self.lock().live.is_some())
            .finish_non_exhaustive()
    }
}

impl PairingInvitationRegistry {
    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn claimed(&self, session_id: PairingSessionId) -> Option<ClaimedPairingInvitation> {
        let mut inner = self.lock();
        let live = inner.live.as_mut()?;
        if live.invitation.session_id != session_id || live.state != InvitationState::Claimed {
            return None;
        }
        // The secret leaves the registry with the first claim; a later caller has nothing
        // left to hand over and waits for the end instead. The offer is public and stays, so
        // the claimed joiner's retry of the same offer is still answered (section 4.1 check 6).
        let offer = live.offer.clone()?;
        Some(ClaimedPairingInvitation {
            qr: live.qr.take()?,
            offer,
        })
    }

    fn is_confirmed(&self, session_id: PairingSessionId) -> bool {
        self.lock().live.as_ref().is_some_and(|live| {
            live.invitation.session_id == session_id && live.state == InvitationState::Confirmed
        })
    }

    /// How long the code may still be shown, or `None` once it is claimed, confirmed or gone.
    fn shown_remaining_ms(&self, session_id: PairingSessionId) -> Option<u64> {
        let inner = self.lock();
        let live = inner.live.as_ref()?;
        if live.invitation.session_id != session_id || live.state != InvitationState::Shown {
            return None;
        }
        Some(
            live.local_deadline_ms
                .saturating_sub(self.clock.now().monotonic_ms()),
        )
    }

    /// Ends a still-shown code whose own deadline passed, as `Expired`.
    fn expire_if_due(&self, session_id: PairingSessionId) {
        let now_monotonic_ms = self.clock.now().monotonic_ms();
        let mut inner = self.lock();
        let due = inner.live.as_ref().is_some_and(|live| {
            live.invitation.session_id == session_id
                && live.state == InvitationState::Shown
                && now_monotonic_ms >= live.local_deadline_ms
        });
        if due {
            self.end_live(&mut inner, PairingInvitationEnd::Expired, now_monotonic_ms);
        }
    }

    fn end_reason(&self, session_id: PairingSessionId) -> Option<PairingInvitationEnd> {
        let mut inner = self.lock();
        prune(&mut inner, self.clock.now().monotonic_ms());
        inner.terminal.get(&session_id).map(|(_, end)| *end)
    }

    pub(crate) fn mark_confirmed(&self, session_id: PairingSessionId) -> bool {
        let mut inner = self.lock();
        let Some(live) = inner.live.as_mut() else {
            return false;
        };
        if live.invitation.session_id != session_id || live.state != InvitationState::Claimed {
            return false;
        }
        live.state = InvitationState::Confirmed;
        // The approval owns every copy of the secret by now.
        live.qr = None;
        live.offer = None;
        live.notify.notify_waiters();
        true
    }

    /// The approval is over: its session id stays terminal so a later X0 is a used code.
    pub(crate) fn finish(&self, session_id: PairingSessionId) {
        let mut inner = self.lock();
        let now_monotonic_ms = self.clock.now().monotonic_ms();
        prune(&mut inner, now_monotonic_ms);
        if inner
            .live
            .as_ref()
            .is_some_and(|live| live.invitation.session_id == session_id)
        {
            let live = inner
                .live
                .take()
                .expect("the matching live invitation was checked above");
            inner.terminal.insert(
                session_id,
                (
                    now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
                    PairingInvitationEnd::Rejected,
                ),
            );
            live.notify.notify_waiters();
        }
    }

    /// Ends the live code, if any: app lock, shutdown and a runtime restart.
    pub(crate) fn cancel_all(&self) {
        let mut inner = self.lock();
        if inner.live.is_some() {
            self.end_live(
                &mut inner,
                PairingInvitationEnd::Cancelled,
                self.clock.now().monotonic_ms(),
            );
        }
    }

    pub(crate) fn end(&self, session_id: PairingSessionId, end: PairingInvitationEnd) {
        let mut inner = self.lock();
        if inner
            .live
            .as_ref()
            .is_some_and(|live| live.invitation.session_id == session_id)
        {
            self.end_live(&mut inner, end, self.clock.now().monotonic_ms());
        }
    }

    fn end_locked(
        &self,
        inner: &mut RegistryInner,
        end: PairingInvitationEnd,
        now_monotonic_ms: u64,
    ) {
        if inner.live.is_some() {
            self.end_live(inner, end, now_monotonic_ms);
        }
    }

    /// Ends the live code and wakes its handle. `Expired` and `Cancelled` also zeroize its
    /// still-held secret; the invitation body owns it until the claim moves it out.
    fn end_live(
        &self,
        inner: &mut RegistryInner,
        end: PairingInvitationEnd,
        now_monotonic_ms: u64,
    ) {
        if let Some(live) = inner.live.take() {
            Self::end_owned(inner, live, end, now_monotonic_ms);
        }
    }

    fn deliver_offer_at(
        &self,
        peer_endpoint_id: IrohEndpointId,
        offer: PairingInvitationOffer,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<PairingInvitationAccepted, PairingInvitationServiceFailure> {
        let mut inner = self.lock();
        prune(&mut inner, now_monotonic_ms);
        let Some(current) = inner.live.as_ref() else {
            return Err(if inner.terminal.contains_key(&offer.offer.session_id) {
                PairingInvitationServiceFailure::Ended
            } else {
                PairingInvitationServiceFailure::Rejected
            });
        };
        if current.invitation.session_id != offer.offer.session_id {
            return Err(if inner.terminal.contains_key(&offer.offer.session_id) {
                PairingInvitationServiceFailure::Ended
            } else {
                PairingInvitationServiceFailure::Rejected
            });
        }
        let mut live = inner
            .live
            .take()
            .expect("the matching live invitation was checked above");
        // Once the code is claimed, only the claimed endpoint can change it, and only with
        // another offer. Everything else is a used code: no state change, close code 5, and
        // neither of the pairing's devices is told. The expiry and the malformed-offer budget
        // below apply while the code is `Shown` only (section 4.1 checks 2 to 4 and 6 to 9).
        match live.state {
            InvitationState::Confirmed => {
                inner.live = Some(live);
                return Err(PairingInvitationServiceFailure::Ended);
            }
            InvitationState::Claimed => {
                if live.joiner_endpoint_id != Some(peer_endpoint_id) {
                    inner.live = Some(live);
                    return Err(PairingInvitationServiceFailure::Ended);
                }
                if live.offer.as_ref() != Some(&offer.offer) {
                    Self::end_owned(
                        &mut inner,
                        live,
                        PairingInvitationEnd::Rejected,
                        now_monotonic_ms,
                    );
                    return Err(PairingInvitationServiceFailure::Ended);
                }
                let accepted = PairingInvitationAccepted::for_offer(&offer.offer)
                    .map_err(|_| PairingInvitationServiceFailure::Rejected)?;
                inner.live = Some(live);
                return Ok(accepted);
            }
            InvitationState::Shown => {}
        }
        if now_wall_ms >= live.invitation.expires_at_ms
            || now_monotonic_ms >= live.local_deadline_ms
        {
            Self::end_owned(
                &mut inner,
                live,
                PairingInvitationEnd::Expired,
                now_monotonic_ms,
            );
            return Err(PairingInvitationServiceFailure::Ended);
        }
        let within_offer_window = offer.offer.expires_at_ms
            > now_wall_ms.saturating_sub(ALLOWED_CLOCK_SKEW_MS)
            && offer.offer.expires_at_ms
                <= now_wall_ms
                    .saturating_add(PAIRING_SESSION_CONTROL_TTL_MS)
                    .saturating_add(ALLOWED_CLOCK_SKEW_MS);
        let valid_apart_from_clock = peer_endpoint_id == offer.offer.initiator_endpoint_id
            && offer.offer.initiator_endpoint_id != self.local_endpoint_id
            && offer.offer.mode == PairingMode::INVITATION
            && offer.validate_shape().is_ok()
            && (self.mode != EndpointMode::RelayOnly
                || offer.offer.relay_urls.is_empty()
                || offer.offer.relay_urls == live.invitation.relay_urls);
        // The code itself is live, so an offer stamped outside the window comes from a device
        // whose clock is more than the allowed skew away: retrying cannot help, so the code
        // ends and says why.
        if valid_apart_from_clock && !within_offer_window {
            Self::end_owned(
                &mut inner,
                live,
                PairingInvitationEnd::ClockSkew,
                now_monotonic_ms,
            );
            return Err(PairingInvitationServiceFailure::Ended);
        }
        if !valid_apart_from_clock {
            live.failed_offers = live.failed_offers.saturating_add(1);
            if live.failed_offers >= PAIRING_INVITATION_OFFER_ATTEMPTS {
                Self::end_owned(
                    &mut inner,
                    live,
                    PairingInvitationEnd::Rejected,
                    now_monotonic_ms,
                );
            } else {
                inner.live = Some(live);
            }
            return Err(PairingInvitationServiceFailure::Rejected);
        }
        let accepted = PairingInvitationAccepted::for_offer(&offer.offer)
            .map_err(|_| PairingInvitationServiceFailure::Rejected)?;
        let secret = std::mem::replace(
            &mut live.invitation.session_secret,
            PairingSessionSecret::from_bytes([0; 32]),
        );
        live.qr = Some(PairingQrPayload {
            version: offer.version,
            offer: offer.offer.clone(),
            session_secret: secret,
            ext: Default::default(),
        });
        live.offer = Some(offer.offer);
        live.joiner_endpoint_id = Some(peer_endpoint_id);
        live.state = InvitationState::Claimed;
        live.notify.notify_waiters();
        inner.live = Some(live);
        Ok(accepted)
    }

    fn end_owned(
        inner: &mut RegistryInner,
        live: LiveInvitation,
        end: PairingInvitationEnd,
        now_monotonic_ms: u64,
    ) {
        // From `Confirmed` on, the code cannot end (section 4.1 check 9). This is the one
        // guard every end path goes through.
        if live.state == InvitationState::Confirmed {
            inner.live = Some(live);
            return;
        }
        inner.terminal.insert(
            live.invitation.session_id,
            (
                now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
                end,
            ),
        );
        live.notify.notify_waiters();
    }

    /// Test-only: whether the registry still holds a non-zero copy of the code's secret.
    #[cfg(test)]
    fn holds_a_nonzero_secret(&self, session_id: PairingSessionId) -> bool {
        let inner = self.lock();
        inner.live.as_ref().is_some_and(|live| {
            live.invitation.session_id == session_id
                && (live
                    .invitation
                    .session_secret
                    .as_bytes()
                    .iter()
                    .any(|byte| *byte != 0)
                    || live.qr.as_ref().is_some_and(|qr| {
                        qr.session_secret.as_bytes().iter().any(|byte| *byte != 0)
                    }))
        })
    }
}

fn prune(inner: &mut RegistryInner, now_monotonic_ms: u64) {
    inner
        .terminal
        .retain(|_, (deadline, _)| *deadline > now_monotonic_ms);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairingInvitationServiceFailure {
    Ended,
    Rejected,
}

/// The account runtime's `PairingInvitationService` implementation.
#[derive(Clone, Debug)]
pub struct PairingInvitationIngress {
    registry: Arc<PairingInvitationRegistry>,
}

impl PairingInvitationIngress {
    #[must_use]
    pub fn new(registry: Arc<PairingInvitationRegistry>) -> Self {
        Self { registry }
    }
}

impl PairingInvitationService for PairingInvitationIngress {
    async fn deliver_offer(
        &self,
        peer: AuthenticatedTransportPeer,
        offer: PairingInvitationOffer,
    ) -> Result<PairingInvitationAccepted, PairingServiceError> {
        let now = self.registry.clock.now();
        self.registry
            .deliver_offer_at(peer.endpoint_id(), offer, now.wall_ms(), now.monotonic_ms())
            .map_err(|error| match error {
                PairingInvitationServiceFailure::Ended => PairingServiceError::InvitationEnded,
                PairingInvitationServiceFailure::Rejected => PairingServiceError::Rejected,
            })
    }
}

/// The existing device makes one code from the OS CSPRNG.
pub(crate) fn new_invitation_secret<E: EntropySource>(
    entropy: &mut E,
) -> Result<(PairingSessionId, PairingSessionSecret), PairingInvitationError> {
    let mut session_id = [0_u8; 16];
    let mut secret = [0_u8; 32];
    entropy.fill(&mut session_id)?;
    entropy.fill(&mut secret)?;
    if session_id.iter().all(|byte| *byte == 0) || secret.iter().all(|byte| *byte == 0) {
        return Err(PairingInvitationError::InvalidRandomValue);
    }
    Ok((
        PairingSessionId::from_bytes(session_id),
        PairingSessionSecret::from_bytes(secret),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };

    use hub_core::{
        bounded::BoundedString,
        ids::DeviceId,
        pairing::{PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer},
        wire::{Ed25519PublicKey, PairingNonce, WireVersion, X25519PublicKey},
    };
    use zeroize::Zeroizing;

    use super::*;
    use crate::pairing_service::{PairingClock, PairingNow};

    struct TestClock {
        wall_ms: AtomicU64,
        monotonic_ms: AtomicU64,
    }

    impl TestClock {
        fn new(wall_ms: u64, monotonic_ms: u64) -> Self {
            Self {
                wall_ms: AtomicU64::new(wall_ms),
                monotonic_ms: AtomicU64::new(monotonic_ms),
            }
        }

        fn set(&self, wall_ms: u64, monotonic_ms: u64) {
            self.wall_ms.store(wall_ms, Ordering::SeqCst);
            self.monotonic_ms.store(monotonic_ms, Ordering::SeqCst);
        }
    }

    impl PairingClock for TestClock {
        fn now(&self) -> PairingNow {
            PairingNow::new(
                self.wall_ms.load(Ordering::SeqCst),
                self.monotonic_ms.load(Ordering::SeqCst),
            )
        }
    }

    const PEER: [u8; 32] = [0x41; 32];

    fn offer(
        endpoint: u8,
        nonce: u8,
        mode: PairingMode,
        relay: Option<&str>,
    ) -> PairingInvitationOffer {
        PairingInvitationOffer {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode,
                session_id: PairingSessionId::from_bytes([7; 16]),
                expires_at_ms: 300_000,
                initiator_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
                initiator_device_id: DeviceId::from_bytes([0x31; 32]),
                proposed_device_generation: 1,
                signing_public_key: Ed25519PublicKey::from_bytes([0x32; 32]),
                encryption_public_key: X25519PublicKey::from_bytes([0x33; 32]),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::new("127.0.0.1:4043".to_owned()).unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(
                    relay
                        .map(|url| vec![BoundedString::new(url.to_owned()).unwrap()])
                        .unwrap_or_default(),
                )
                .unwrap(),
                initiator_nonce: PairingNonce::from_bytes([nonce; 32]),
            },
            ext: Default::default(),
        }
    }

    fn invitation(relay: Option<&str>) -> PairingInvitation {
        PairingInvitation {
            version: WireVersion::new(),
            mode: PairingMode::INVITATION,
            session_id: PairingSessionId::from_bytes([7; 16]),
            expires_at_ms: 300_000,
            approver_endpoint_id: IrohEndpointId::from_bytes([0x40; 32]),
            direct_addresses: PairingDirectAddresses::new(vec![
                BoundedString::new("127.0.0.1:4044".to_owned()).unwrap(),
            ])
            .unwrap(),
            relay_urls: PairingRelayUrls::new(
                relay
                    .map(|url| vec![BoundedString::new(url.to_owned()).unwrap()])
                    .unwrap_or_default(),
            )
            .unwrap(),
            session_secret: PairingSessionSecret::from_bytes([0x44; 32]),
            ext: Default::default(),
        }
    }

    fn registry(mode: EndpointMode) -> (Arc<PairingInvitationRegistry>, Arc<TestClock>) {
        let clock = Arc::new(TestClock::new(1_000, 0));
        (
            Arc::new(PairingInvitationRegistry::with_clock(
                mode,
                IrohEndpointId::from_bytes([0x40; 32]),
                clock.clone(),
            )),
            clock,
        )
    }

    fn open(
        registry: &Arc<PairingInvitationRegistry>,
        relay: Option<&str>,
    ) -> OpenPairingInvitation {
        registry
            .open(invitation(relay), Zeroizing::new("hubjoin:test".to_owned()))
            .unwrap()
    }

    #[tokio::test]
    async fn shown_code_is_claimed_by_the_first_valid_offer() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let offer = offer(PEER[0], 1, PairingMode::INVITATION, None);
        let accepted = registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer.clone(), 1_000, 0)
            .unwrap();
        assert_eq!(accepted.session_id, offer.offer.session_id);
        let claimed = opened.handle.claimed().await.unwrap();
        assert_eq!(claimed.qr().offer, offer.offer);
        assert_eq!(claimed.qr().session_secret.as_bytes(), &[0x44; 32]);
    }

    #[test]
    fn shown_code_refuses_an_offer_whose_endpoint_is_not_the_tls_peer() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let offer = offer(PEER[0], 1, PairingMode::INVITATION, None);
        assert_eq!(
            registry.deliver_offer_at(IrohEndpointId::from_bytes([0x99; 32]), offer, 1_000, 0),
            Err(PairingInvitationServiceFailure::Rejected)
        );
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn shown_code_refuses_a_forward_mode_offer() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let offer = offer(PEER[0], 1, PairingMode::QR, None);
        assert_eq!(
            registry.deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer, 1_000, 0),
            Err(PairingInvitationServiceFailure::Rejected)
        );
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn shown_code_repeats_its_answer_to_the_same_offer() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let _opened = open(&registry, None);
        let offer = offer(PEER[0], 1, PairingMode::INVITATION, None);
        let first = registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer.clone(), 1_000, 0)
            .unwrap();
        let second = registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer, 1_000, 0)
            .unwrap();
        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn the_claimed_endpoints_repeated_offer_is_answered_after_the_claim_was_taken() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let offer = offer(PEER[0], 1, PairingMode::INVITATION, None);
        let first = registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer.clone(), 1_000, 0)
            .unwrap();
        opened.handle.claimed().await.unwrap();
        let again = registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), offer, 1_000, 0)
            .unwrap();
        assert_eq!(first, again);
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn shown_code_ends_when_the_same_device_sends_a_different_offer() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let first = offer(PEER[0], 1, PairingMode::INVITATION, None);
        registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), first, 1_000, 0)
            .unwrap();
        let changed = offer(PEER[0], 2, PairingMode::INVITATION, None);
        assert_eq!(
            registry.deliver_offer_at(IrohEndpointId::from_bytes(PEER), changed, 1_000, 0),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert_eq!(
            opened.handle.end_reason(),
            Some(PairingInvitationEnd::Rejected)
        );
    }

    #[tokio::test]
    async fn second_scanner_is_refused_as_a_used_code_before_c1_finishes_and_the_first_session_is_kept()
     {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes([0x99; 32]),
                offer(0x99, 1, PairingMode::INVITATION, None),
                1_000,
                0
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert!(opened.handle.end_reason().is_none());
        assert_eq!(
            opened
                .handle
                .claimed()
                .await
                .unwrap()
                .qr()
                .offer
                .initiator_endpoint_id,
            IrohEndpointId::from_bytes(PEER)
        );
    }

    #[test]
    fn second_scanner_is_refused_while_words_are_shown_and_neither_device_is_told() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes([0x99; 32]),
                offer(0x99, 1, PairingMode::INVITATION, None),
                1_000,
                0
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn second_scanner_after_both_confirmed_is_refused_and_the_pairing_completes() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let first = offer(PEER[0], 1, PairingMode::INVITATION, None);
        registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), first, 1_000, 0)
            .unwrap();
        assert!(opened.handle.mark_confirmed());
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes([0x99; 32]),
                offer(0x99, 1, PairingMode::INVITATION, None),
                1_000,
                0
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert!(opened.handle.end_reason().is_none());
        assert!(
            !opened.handle.mark_confirmed(),
            "a code cannot change state after confirmation"
        );
    }

    #[tokio::test]
    async fn second_scanner_with_malformed_offers_cannot_end_a_claimed_code() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        // Another endpoint's malformed offers must not touch the claimed code, whether it
        // names itself or spoofs the claimed endpoint id in the offer's initiator field.
        for nonce in 0..PAIRING_INVITATION_OFFER_ATTEMPTS {
            assert_eq!(
                registry.deliver_offer_at(
                    IrohEndpointId::from_bytes([0x99; 32]),
                    offer(0x99, nonce, PairingMode::QR, None),
                    1_000,
                    0
                ),
                Err(PairingInvitationServiceFailure::Ended)
            );
            assert_eq!(
                registry.deliver_offer_at(
                    IrohEndpointId::from_bytes([0x99; 32]),
                    offer(PEER[0], nonce, PairingMode::QR, None),
                    1_000,
                    0
                ),
                Err(PairingInvitationServiceFailure::Ended)
            );
        }
        assert!(opened.handle.end_reason().is_none());
        assert_eq!(
            opened
                .handle
                .claimed()
                .await
                .unwrap()
                .qr()
                .offer
                .initiator_endpoint_id,
            IrohEndpointId::from_bytes(PEER)
        );
    }

    #[tokio::test]
    async fn second_scanner_after_the_codes_expiry_cannot_end_a_claimed_code() {
        let (registry, clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        clock.set(300_001, PAIRING_SESSION_CONTROL_TTL_MS + 1);
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes([0x99; 32]),
                offer(0x99, 2, PairingMode::INVITATION, None),
                300_001,
                PAIRING_SESSION_CONTROL_TTL_MS + 1
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert!(opened.handle.end_reason().is_none());
        assert!(opened.handle.claimed().await.is_ok());
    }

    #[test]
    fn second_scanner_with_malformed_offers_cannot_end_a_confirmed_code() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        assert!(opened.handle.mark_confirmed());
        for nonce in 0..PAIRING_INVITATION_OFFER_ATTEMPTS {
            assert_eq!(
                registry.deliver_offer_at(
                    IrohEndpointId::from_bytes([0x99; 32]),
                    offer(PEER[0], nonce, PairingMode::QR, None),
                    1_000,
                    0
                ),
                Err(PairingInvitationServiceFailure::Ended)
            );
        }
        assert!(opened.handle.end_reason().is_none());
        assert!(
            !opened.handle.mark_confirmed(),
            "the confirmed session must still be live and unchanged"
        );
    }

    #[test]
    fn second_scanner_after_the_codes_expiry_cannot_end_a_confirmed_code() {
        let (registry, clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        assert!(opened.handle.mark_confirmed());
        clock.set(300_001, PAIRING_SESSION_CONTROL_TTL_MS + 1);
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes([0x99; 32]),
                offer(0x99, 2, PairingMode::INVITATION, None),
                300_001,
                PAIRING_SESSION_CONTROL_TTL_MS + 1
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert!(opened.handle.end_reason().is_none());
        assert!(!opened.handle.mark_confirmed());
    }

    /// The registry has no timer: the handle's own wait ends an unclaimed code at its deadline,
    /// with no X0 ever arriving and no other wake.
    #[tokio::test(start_paused = true)]
    async fn an_unclaimed_code_ends_as_expired_without_any_offer() {
        let (first_registry, clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&first_registry, None);
        let ended = tokio::spawn({
            let handle = opened.handle.clone();
            async move { handle.ended().await }
        });
        tokio::task::yield_now().await;
        clock.set(
            1_000 + PAIRING_SESSION_CONTROL_TTL_MS,
            PAIRING_SESSION_CONTROL_TTL_MS,
        );
        tokio::time::advance(Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS)).await;
        assert_eq!(ended.await.unwrap(), PairingInvitationEnd::Expired);
        assert_eq!(
            opened.handle.end_reason(),
            Some(PairingInvitationEnd::Expired)
        );

        let (second_registry, clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&second_registry, None);
        let claimed = tokio::spawn({
            let handle = opened.handle.clone();
            async move { handle.claimed().await }
        });
        tokio::task::yield_now().await;
        clock.set(
            1_000 + PAIRING_SESSION_CONTROL_TTL_MS,
            PAIRING_SESSION_CONTROL_TTL_MS,
        );
        tokio::time::advance(Duration::from_millis(PAIRING_SESSION_CONTROL_TTL_MS)).await;
        assert_eq!(
            claimed.await.unwrap().unwrap_err(),
            PairingInvitationEnd::Expired
        );
    }

    #[tokio::test]
    async fn shown_code_expires_by_wall_clock_and_by_monotonic_deadline() {
        let (registry, clock) = registry(EndpointMode::LocalOnly);
        let first = open(&registry, None);
        clock.set(300_001, 0);
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                300_001,
                0
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert_eq!(first.handle.ended().await, PairingInvitationEnd::Expired);

        clock.set(1_000, 0);
        let second = open(&registry, None);
        clock.set(1_001, PAIRING_SESSION_CONTROL_TTL_MS + 1);
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_001,
                PAIRING_SESSION_CONTROL_TTL_MS + 1
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
        assert_eq!(second.handle.ended().await, PairingInvitationEnd::Expired);
    }

    #[tokio::test]
    async fn cancelled_code_answers_later_offers_with_the_ended_code() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        opened.handle.cancel();
        assert_eq!(opened.handle.ended().await, PairingInvitationEnd::Cancelled);
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0
            ),
            Err(PairingInvitationServiceFailure::Ended)
        );
    }

    #[tokio::test]
    async fn opening_a_new_code_ends_the_previous_one() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let first = open(&registry, None);
        let mut next = invitation(None);
        next.session_id = PairingSessionId::from_bytes([8; 16]);
        let second = registry
            .open(next, Zeroizing::new("hubjoin:test2".to_owned()))
            .unwrap();
        assert_eq!(first.handle.ended().await, PairingInvitationEnd::Replaced);
        assert!(second.handle.end_reason().is_none());
    }

    #[tokio::test]
    async fn malformed_offers_spend_the_budget_and_then_end_the_code() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        for _ in 0..PAIRING_INVITATION_OFFER_ATTEMPTS {
            assert_eq!(
                registry.deliver_offer_at(
                    IrohEndpointId::from_bytes(PEER),
                    offer(PEER[0], 1, PairingMode::QR, None),
                    1_000,
                    0
                ),
                Err(PairingInvitationServiceFailure::Rejected)
            );
        }
        assert_eq!(opened.handle.ended().await, PairingInvitationEnd::Rejected);
    }

    #[tokio::test]
    async fn live_invitation_accepts_a_slow_joiner_within_clock_skew() {
        let (registry, _) = registry(EndpointMode::LocalOnly);
        let now = ALLOWED_CLOCK_SKEW_MS + 1_000;
        let mut code = invitation(None);
        code.expires_at_ms = now + PAIRING_SESSION_CONTROL_TTL_MS;
        let _opened = registry
            .open(code, Zeroizing::new("hubjoin:test".to_owned()))
            .unwrap();
        let mut skewed = offer(PEER[0], 1, PairingMode::INVITATION, None);
        skewed.offer.expires_at_ms = now - 1;
        registry
            .deliver_offer_at(IrohEndpointId::from_bytes(PEER), skewed, now, 0)
            .unwrap();
    }

    /// UX-3: an offer from a device whose clock is more than the allowed skew away ends the
    /// live code as `ClockSkew` at once, in either direction, so the approver can say so.
    #[tokio::test]
    async fn an_offer_outside_the_clock_skew_ends_the_code_as_clock_skew() {
        let now = 1_000 + ALLOWED_CLOCK_SKEW_MS;
        for expires_at_ms in [
            now - ALLOWED_CLOCK_SKEW_MS,
            now + PAIRING_SESSION_CONTROL_TTL_MS + ALLOWED_CLOCK_SKEW_MS + 1,
        ] {
            let (registry, _clock) = registry(EndpointMode::LocalOnly);
            let mut opened_invitation = invitation(None);
            opened_invitation.expires_at_ms = now + PAIRING_SESSION_CONTROL_TTL_MS;
            let opened = registry
                .open(opened_invitation, Zeroizing::new("hubjoin:test".to_owned()))
                .unwrap();
            let mut skewed = offer(PEER[0], 1, PairingMode::INVITATION, None);
            skewed.offer.expires_at_ms = expires_at_ms;
            assert_eq!(
                registry.deliver_offer_at(IrohEndpointId::from_bytes(PEER), skewed, now, 0),
                Err(PairingInvitationServiceFailure::Ended)
            );
            assert_eq!(opened.handle.ended().await, PairingInvitationEnd::ClockSkew);
        }
    }

    #[test]
    fn unknown_session_offer_changes_nothing() {
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        let mut unknown = offer(PEER[0], 1, PairingMode::INVITATION, None);
        unknown.offer.session_id = PairingSessionId::from_bytes([0x55; 16]);
        assert_eq!(
            registry.deliver_offer_at(IrohEndpointId::from_bytes(PEER), unknown, 1_000, 0),
            Err(PairingInvitationServiceFailure::Rejected)
        );
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn privacy_mode_refuses_an_offer_naming_another_relay() {
        let (registry, _clock) = registry(EndpointMode::RelayOnly);
        let opened = open(&registry, Some("https://relay.example/"));
        assert_eq!(
            registry.deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(
                    PEER[0],
                    1,
                    PairingMode::INVITATION,
                    Some("https://other.example/")
                ),
                1_000,
                0
            ),
            Err(PairingInvitationServiceFailure::Rejected)
        );
        assert!(opened.handle.end_reason().is_none());
    }

    #[test]
    fn scanned_offer_origin_refuses_invitation_mode_and_the_reverse() {
        let inverse = PairingQrPayload {
            version: WireVersion::new(),
            offer: offer(PEER[0], 1, PairingMode::INVITATION, None).offer,
            session_secret: PairingSessionSecret::from_bytes([0x45; 32]),
            ext: Default::default(),
        };
        assert_eq!(
            inverse.validate_for_mode(PairingMode::QR),
            Err(PairingShapeError::UnknownMode(
                PairingMode::INVITATION.code()
            ))
        );
        assert_eq!(inverse.validate_for_mode(PairingMode::INVITATION), Ok(()));
        let forward = PairingQrPayload {
            version: WireVersion::new(),
            offer: offer(PEER[0], 1, PairingMode::QR, None).offer,
            session_secret: PairingSessionSecret::from_bytes([0x46; 32]),
            ext: Default::default(),
        };
        assert_eq!(forward.validate_for_mode(PairingMode::QR), Ok(()));
        assert_eq!(
            forward.validate_for_mode(PairingMode::INVITATION),
            Err(PairingShapeError::UnknownMode(PairingMode::QR.code()))
        );
    }

    #[tokio::test]
    async fn code_secret_is_zeroized_on_every_end() {
        for end in [
            PairingInvitationEnd::Cancelled,
            PairingInvitationEnd::Expired,
            PairingInvitationEnd::Rejected,
            PairingInvitationEnd::Replaced,
            PairingInvitationEnd::ClockSkew,
        ] {
            let (registry, clock) = registry(EndpointMode::LocalOnly);
            let opened = open(&registry, None);
            match end {
                PairingInvitationEnd::Cancelled => opened.handle.cancel(),
                PairingInvitationEnd::Expired => {
                    clock.set(300_001, 0);
                    let _ = registry.deliver_offer_at(
                        IrohEndpointId::from_bytes(PEER),
                        offer(PEER[0], 1, PairingMode::INVITATION, None),
                        300_001,
                        0,
                    );
                }
                PairingInvitationEnd::Rejected => {
                    for _ in 0..PAIRING_INVITATION_OFFER_ATTEMPTS {
                        let _ = registry.deliver_offer_at(
                            IrohEndpointId::from_bytes(PEER),
                            offer(PEER[0], 1, PairingMode::QR, None),
                            1_000,
                            0,
                        );
                    }
                }
                PairingInvitationEnd::Replaced => {
                    let mut next = invitation(None);
                    next.session_id = PairingSessionId::from_bytes([8; 16]);
                    let _ = registry
                        .open(next, Zeroizing::new("hubjoin:test2".to_owned()))
                        .unwrap();
                }
                PairingInvitationEnd::ClockSkew => {
                    let mut skewed = offer(PEER[0], 1, PairingMode::INVITATION, None);
                    skewed.offer.expires_at_ms =
                        1_000 + PAIRING_SESSION_CONTROL_TTL_MS + ALLOWED_CLOCK_SKEW_MS + 1;
                    let _ = registry.deliver_offer_at(
                        IrohEndpointId::from_bytes(PEER),
                        skewed,
                        1_000,
                        0,
                    );
                }
            }
            assert_eq!(opened.handle.end_reason(), Some(end));
            assert_eq!(opened.handle.ended().await, end);
            assert!(
                !registry.holds_a_nonzero_secret(PairingSessionId::from_bytes([7; 16])),
                "the registry still holds a secret after {end:?}"
            );
        }

        // The claim hand-over moves the only copy to the approval.
        let (registry, _clock) = registry(EndpointMode::LocalOnly);
        let opened = open(&registry, None);
        registry
            .deliver_offer_at(
                IrohEndpointId::from_bytes(PEER),
                offer(PEER[0], 1, PairingMode::INVITATION, None),
                1_000,
                0,
            )
            .unwrap();
        let claimed = opened.handle.claimed().await.unwrap();
        assert_eq!(claimed.qr().session_secret.as_bytes(), &[0x44; 32]);
        assert!(
            !registry.holds_a_nonzero_secret(opened.handle.session_id()),
            "the registry still holds a secret after the claim hand-over"
        );
        assert!(
            registry.claimed(opened.handle.session_id()).is_none(),
            "the payload may leave the registry only once"
        );
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingInvitationError {
    #[error("the pairing transport is not ready")]
    NetworkNotReady,
    #[error("pairing invitation generated an all-zero random value")]
    InvalidRandomValue,
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error(transparent)]
    Shape(#[from] PairingShapeError),
    #[error("pairing invitation code could not be encoded")]
    Codec,
}
