use std::collections::BTreeMap;

use hub_core::{
    ids::{IrohEndpointId, PairingSessionId},
    limits::PAIRING_SESSION_CONTROL_TTL_MS,
    pairing::{PairingPreAuthorizationTranscript, PairingQrPayload, PairingSessionSecret},
};

pub const MAX_ACTIVE_PAIRING_SESSIONS: usize = 8;
pub const MAX_PAIRING_SESSION_RECORDS: usize = 64;
pub const MAX_PAIRING_ATTEMPTS: u8 = 5;
pub const PAIRING_PROVISIONAL_CLAIM_TTL_MS: u64 = 30_000;

#[derive(Default)]
pub struct PairingSessionRegistry {
    active: BTreeMap<PairingSessionId, PairingSessionEntry>,
    terminal: BTreeMap<PairingSessionId, u64>,
    next_claim_generation: u64,
}

struct PairingSessionEntry {
    payload: PairingQrPayload,
    local_deadline_ms: u64,
    failed_attempts: u8,
    provisional_claim: Option<ProvisionalClaim>,
    /// #79: the approver endpoint a code-based attempt may dial from. Forward sessions stay
    /// unpinned.
    pinned_approver: Option<IrohEndpointId>,
}

#[derive(Clone, Copy)]
struct ProvisionalClaim {
    approver_endpoint_id: IrohEndpointId,
    generation: u64,
    deadline_ms: u64,
    state: PairingClaimState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairingClaimState {
    Reserved,
    ProofValidated,
    Confirmed,
}

impl std::fmt::Debug for PairingSessionRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingSessionRegistry")
            .field("active_count", &self.active.len())
            .field("terminal_count", &self.terminal.len())
            .finish_non_exhaustive()
    }
}

impl PairingSessionRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_local(
        &mut self,
        payload: PairingQrPayload,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        Self::validate_payload(&payload)?;
        Self::validate_advertised_ttl(&payload, now_wall_ms)?;
        self.insert_validated(payload, now_wall_ms, now_monotonic_ms)
    }

    pub fn observe(
        &mut self,
        payload: PairingQrPayload,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        Self::validate_payload(&payload)?;
        Self::validate_advertised_ttl(&payload, now_wall_ms)?;
        self.insert_validated(payload, now_wall_ms, now_monotonic_ms)
    }

    /// #79: a joiner started from a `hubjoin:` code accepts its approver alone.
    pub fn pin_approver(
        &mut self,
        session_id: PairingSessionId,
        approver_endpoint_id: IrohEndpointId,
    ) -> Result<(), PairingSessionRegistryError> {
        let entry = self
            .active
            .get_mut(&session_id)
            .ok_or(PairingSessionRegistryError::UnknownSession)?;
        if entry.pinned_approver.is_some_and(|pinned| pinned != approver_endpoint_id) {
            return Err(PairingSessionRegistryError::WrongApprover);
        }
        entry.pinned_approver = Some(approver_endpoint_id);
        Ok(())
    }

    fn validate_payload(payload: &PairingQrPayload) -> Result<(), PairingSessionRegistryError> {
        payload
            .validate_offer_shape()
            .map_err(|_| PairingSessionRegistryError::InvalidPayload)
    }

    fn validate_advertised_ttl(
        payload: &PairingQrPayload,
        now_wall_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        if payload.offer.expires_at_ms > now_wall_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS)
        {
            return Err(PairingSessionRegistryError::AdvertisedTtlTooLong);
        }
        Ok(())
    }

    fn insert_validated(
        &mut self,
        payload: PairingQrPayload,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        if payload.offer.expires_at_ms <= now_wall_ms {
            return Err(PairingSessionRegistryError::Expired);
        }
        let session_id = payload.offer.session_id;
        if self.active.contains_key(&session_id) {
            return Err(PairingSessionRegistryError::DuplicateActiveSession);
        }
        if self.terminal.contains_key(&session_id) {
            return Err(PairingSessionRegistryError::TerminalReplay);
        }
        if self.active.len() >= MAX_ACTIVE_PAIRING_SESSIONS {
            return Err(PairingSessionRegistryError::ActiveSessionLimit);
        }
        if self.active.len().saturating_add(self.terminal.len()) >= MAX_PAIRING_SESSION_RECORDS {
            return Err(PairingSessionRegistryError::SessionRecordLimit);
        }
        self.active.insert(
            session_id,
            PairingSessionEntry {
                payload,
                local_deadline_ms: now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
                failed_attempts: 0,
                provisional_claim: None,
                pinned_approver: None,
            },
        );
        Ok(())
    }

    pub fn reserve_claim(
        &mut self,
        session_id: PairingSessionId,
        approver_endpoint_id: IrohEndpointId,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<PairingClaimReservation, PairingSessionRegistryError> {
        if approver_endpoint_id
            .as_bytes()
            .iter()
            .all(|byte| *byte == 0)
        {
            return Err(PairingSessionRegistryError::ZeroApproverEndpointId);
        }
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(session_id);
        let entry = self.active.get_mut(&session_id).ok_or(missing)?;
        // #79: refuse a foreign approver before a claim or any HPKE work, so a stranger cannot
        // spend this session's attempt budget.
        if entry
            .pinned_approver
            .is_some_and(|pinned| pinned != approver_endpoint_id)
        {
            return Err(PairingSessionRegistryError::WrongApprover);
        }
        if entry.provisional_claim.is_some() {
            return Ok(PairingClaimReservation::Busy);
        }
        let generation = self
            .next_claim_generation
            .checked_add(1)
            .ok_or(PairingSessionRegistryError::ClaimGenerationExhausted)?;
        self.next_claim_generation = generation;
        let token = PairingClaimToken {
            session_id,
            approver_endpoint_id,
            generation,
        };
        entry.provisional_claim = Some(ProvisionalClaim {
            approver_endpoint_id,
            generation,
            deadline_ms: now_monotonic_ms.saturating_add(PAIRING_PROVISIONAL_CLAIM_TTL_MS),
            state: PairingClaimState::Reserved,
        });
        Ok(PairingClaimReservation::Reserved(token))
    }

    pub fn release_claim(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get_mut(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim {
            Some(claim) if claim.matches(token) && claim.state == PairingClaimState::Reserved => {
                entry.provisional_claim = None;
                Ok(())
            }
            Some(claim) if claim.matches(token) => {
                Err(PairingSessionRegistryError::ClaimAlreadyValidated)
            }
            Some(_) => Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
    }

    pub fn validate_reserved_offer(
        &mut self,
        transcript: &PairingPreAuthorizationTranscript,
        token: PairingClaimToken,
        authenticated_endpoint_id: IrohEndpointId,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let session_id = transcript.offer.session_id;
        if session_id != token.session_id {
            return Err(PairingSessionRegistryError::ClaimTokenMismatch);
        }
        let missing = self.missing_error(session_id);
        let entry = self.active.get_mut(&session_id).ok_or(missing)?;
        match entry.provisional_claim {
            Some(claim)
                if claim.matches(token)
                    && claim.approver_endpoint_id == authenticated_endpoint_id
                    && claim.state == PairingClaimState::Reserved => {}
            Some(claim) if claim.matches(token) && claim.state != PairingClaimState::Reserved => {
                return Err(PairingSessionRegistryError::ClaimAlreadyValidated);
            }
            Some(_) => return Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => return Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
        if entry.payload.offer != transcript.offer {
            return Err(PairingSessionRegistryError::TranscriptOfferMismatch);
        }
        Ok(())
    }

    pub(crate) fn mark_proof_validated(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get_mut(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim.as_mut() {
            Some(claim) if claim.matches(token) && claim.state == PairingClaimState::Reserved => {
                claim.state = PairingClaimState::ProofValidated;
                Ok(())
            }
            Some(claim) if claim.matches(token) => {
                Err(PairingSessionRegistryError::ClaimAlreadyValidated)
            }
            Some(_) => Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
    }

    pub(crate) fn validated_session_secret(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<&PairingSessionSecret, PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim {
            Some(claim)
                if claim.matches(token) && claim.state == PairingClaimState::ProofValidated =>
            {
                Ok(&entry.payload.session_secret)
            }
            Some(claim) if claim.matches(token) => {
                Err(PairingSessionRegistryError::ClaimNotAwaitingConfirmation)
            }
            Some(_) => Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
    }

    pub(crate) fn mark_confirmation_validated(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get_mut(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim.as_mut() {
            Some(claim)
                if claim.matches(token) && claim.state == PairingClaimState::ProofValidated =>
            {
                claim.state = PairingClaimState::Confirmed;
                Ok(())
            }
            Some(claim) if claim.matches(token) => {
                Err(PairingSessionRegistryError::ClaimNotAwaitingConfirmation)
            }
            Some(_) => Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
    }

    pub(crate) fn take_confirmed_session_secret(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<PairingSessionSecret, PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim {
            Some(claim) if claim.matches(token) && claim.state == PairingClaimState::Confirmed => {}
            Some(claim) if claim.matches(token) => {
                return Err(PairingSessionRegistryError::ClaimNotAwaitingConfirmation);
            }
            Some(_) => return Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => return Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
        let entry = self
            .active
            .remove(&token.session_id)
            .expect("confirmed pairing entry was checked above");
        self.terminal.insert(
            token.session_id,
            now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
        );
        Ok(entry.payload.session_secret)
    }

    pub(crate) fn terminalize_validated_claim(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let missing = self.missing_error(token.session_id);
        let entry = self.active.get(&token.session_id).ok_or(missing)?;
        match entry.provisional_claim {
            Some(claim) if claim.matches(token) && claim.state != PairingClaimState::Reserved => {}
            Some(claim) if claim.matches(token) => {
                return Err(PairingSessionRegistryError::ClaimNotValidated);
            }
            Some(_) => return Err(PairingSessionRegistryError::ClaimTokenMismatch),
            None => return Err(PairingSessionRegistryError::NoProvisionalClaim),
        }
        self.terminalize(token.session_id, now_monotonic_ms)
    }

    pub fn record_failed_attempt(
        &mut self,
        token: PairingClaimToken,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<PairingAttemptOutcome, PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        let remaining = {
            let missing = self.missing_error(token.session_id);
            let entry = self.active.get_mut(&token.session_id).ok_or(missing)?;
            match entry.provisional_claim {
                Some(claim)
                    if claim.matches(token) && claim.state == PairingClaimState::Reserved => {}
                Some(claim) if claim.matches(token) => {
                    return Err(PairingSessionRegistryError::ClaimAlreadyValidated);
                }
                Some(_) => return Err(PairingSessionRegistryError::ClaimTokenMismatch),
                None => return Err(PairingSessionRegistryError::NoProvisionalClaim),
            }
            entry.provisional_claim = None;
            entry.failed_attempts = entry.failed_attempts.saturating_add(1);
            MAX_PAIRING_ATTEMPTS.saturating_sub(entry.failed_attempts)
        };
        if remaining == 0 {
            self.terminalize(token.session_id, now_monotonic_ms)?;
            Ok(PairingAttemptOutcome::Closed)
        } else {
            Ok(PairingAttemptOutcome::Retryable {
                remaining_attempts: remaining,
            })
        }
    }

    pub fn cancel(
        &mut self,
        session_id: PairingSessionId,
        now_wall_ms: u64,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        self.prune(now_wall_ms, now_monotonic_ms);
        self.terminalize(session_id, now_monotonic_ms)
    }

    pub fn prune(&mut self, now_wall_ms: u64, now_monotonic_ms: u64) -> usize {
        self.terminal
            .retain(|_, deadline_ms| *deadline_ms > now_monotonic_ms);
        for entry in self.active.values_mut() {
            if entry.provisional_claim.is_some_and(|claim| {
                claim.deadline_ms <= now_monotonic_ms && claim.state == PairingClaimState::Reserved
            }) {
                entry.provisional_claim = None;
            }
        }
        let expired = self
            .active
            .iter()
            .filter_map(|(session_id, entry)| {
                (entry.payload.offer.expires_at_ms <= now_wall_ms
                    || entry.local_deadline_ms <= now_monotonic_ms
                    || entry.provisional_claim.is_some_and(|claim| {
                        claim.deadline_ms <= now_monotonic_ms
                            && claim.state != PairingClaimState::Reserved
                    }))
                .then_some(*session_id)
            })
            .collect::<Vec<_>>();
        for session_id in &expired {
            let removed = self.active.remove(session_id);
            debug_assert!(removed.is_some());
            self.terminal.insert(
                *session_id,
                now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
            );
        }
        expired.len()
    }

    /// #79: the active session pinned to `approver`, for a close before its C1 handoff.
    #[must_use]
    pub fn pinned_session(&self, approver: IrohEndpointId) -> Option<PairingSessionId> {
        self.active
            .iter()
            .find(|(_, entry)| entry.pinned_approver == Some(approver))
            .map(|(session_id, _)| *session_id)
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    #[must_use]
    pub fn record_count(&self) -> usize {
        self.active.len().saturating_add(self.terminal.len())
    }

    fn terminalize(
        &mut self,
        session_id: PairingSessionId,
        now_monotonic_ms: u64,
    ) -> Result<(), PairingSessionRegistryError> {
        if self.active.remove(&session_id).is_none() {
            return Err(self.missing_error(session_id));
        }
        self.terminal.insert(
            session_id,
            now_monotonic_ms.saturating_add(PAIRING_SESSION_CONTROL_TTL_MS),
        );
        Ok(())
    }

    fn missing_error(&self, session_id: PairingSessionId) -> PairingSessionRegistryError {
        if self.terminal.contains_key(&session_id) {
            PairingSessionRegistryError::TerminalReplay
        } else {
            PairingSessionRegistryError::UnknownSession
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingClaimReservation {
    Reserved(PairingClaimToken),
    Busy,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairingClaimToken {
    session_id: PairingSessionId,
    approver_endpoint_id: IrohEndpointId,
    generation: u64,
}

impl PairingClaimToken {
    #[must_use]
    pub const fn session_id(self) -> PairingSessionId {
        self.session_id
    }
}

impl std::fmt::Debug for PairingClaimToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PairingClaimToken([REDACTED])")
    }
}

impl ProvisionalClaim {
    fn matches(self, token: PairingClaimToken) -> bool {
        self.approver_endpoint_id == token.approver_endpoint_id
            && self.generation == token.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingAttemptOutcome {
    Retryable { remaining_attempts: u8 },
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingSessionRegistryError {
    #[error("pairing QR payload is invalid")]
    InvalidPayload,
    #[error("pairing advertised expiry exceeds the session TTL")]
    AdvertisedTtlTooLong,
    #[error("pairing session is already expired")]
    Expired,
    #[error("pairing session is already active")]
    DuplicateActiveSession,
    #[error("pairing session id was already consumed")]
    TerminalReplay,
    #[error("pairing active-session limit is reached")]
    ActiveSessionLimit,
    #[error("pairing session-record limit is reached")]
    SessionRecordLimit,
    #[error("pairing session is unknown")]
    UnknownSession,
    #[error("pairing approver EndpointId must not be zero")]
    ZeroApproverEndpointId,
    #[error("pairing provisional claim token does not match")]
    ClaimTokenMismatch,
    #[error("pairing session has no provisional claim")]
    NoProvisionalClaim,
    #[error("pairing provisional claim proof is already validated")]
    ClaimAlreadyValidated,
    #[error("pairing claim is not awaiting cryptographic confirmation")]
    ClaimNotAwaitingConfirmation,
    #[error("pairing claim proof is not validated")]
    ClaimNotValidated,
    #[error("pairing claim generation space is exhausted")]
    ClaimGenerationExhausted,
    #[error("pairing transcript does not contain the exact registered offer")]
    TranscriptOfferMismatch,
    #[error("pairing session is pinned to another approver")]
    WrongApprover,
}

#[cfg(test)]
mod pinning_tests {
    use super::*;
    use hub_core::{
        bounded::BoundedString,
        ids::DeviceId,
        pairing::{
            PairingDirectAddresses, PairingRelayUrls, PairingSessionOffer, PairingSessionSecret,
        },
        wire::{Ed25519PublicKey, PairingMode, PairingNonce, WireVersion, X25519PublicKey},
    };

    fn payload(mode: PairingMode) -> PairingQrPayload {
        PairingQrPayload {
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode,
                session_id: PairingSessionId::from_bytes([1; 16]),
                expires_at_ms: 300_001,
                initiator_endpoint_id: IrohEndpointId::from_bytes([2; 32]),
                initiator_device_id: DeviceId::from_bytes([3; 32]),
                proposed_device_generation: 1,
                signing_public_key: Ed25519PublicKey::from_bytes([4; 32]),
                encryption_public_key: X25519PublicKey::from_bytes([5; 32]),
                direct_addresses: PairingDirectAddresses::new(vec![
                    BoundedString::new("127.0.0.1:4045".to_owned()).unwrap(),
                ])
                .unwrap(),
                relay_urls: PairingRelayUrls::new(Vec::new()).unwrap(),
                initiator_nonce: PairingNonce::from_bytes([6; 32]),
            },
            session_secret: PairingSessionSecret::from_bytes([7; 32]),
            ext: Default::default(),
        }
    }

    #[test]
    fn a_pinned_session_refuses_another_approver_without_spending_the_attempt_budget() {
        let mut registry = PairingSessionRegistry::new();
        registry
            .create_local(payload(PairingMode::INVITATION), 1_000, 0)
            .unwrap();
        let session_id = PairingSessionId::from_bytes([1; 16]);
        registry
            .pin_approver(session_id, IrohEndpointId::from_bytes([9; 32]))
            .unwrap();
        assert_eq!(
            registry.reserve_claim(
                session_id,
                IrohEndpointId::from_bytes([8; 32]),
                1_000,
                0
            ),
            Err(PairingSessionRegistryError::WrongApprover)
        );
        assert!(matches!(
            registry
                .reserve_claim(
                    session_id,
                    IrohEndpointId::from_bytes([9; 32]),
                    1_000,
                    0
                )
                .unwrap(),
            PairingClaimReservation::Reserved(_)
        ));
    }

    #[test]
    fn forward_sessions_stay_unpinned() {
        let mut registry = PairingSessionRegistry::new();
        registry
            .create_local(payload(PairingMode::QR), 1_000, 0)
            .unwrap();
        assert!(matches!(
            registry
                .reserve_claim(
                    PairingSessionId::from_bytes([1; 16]),
                    IrohEndpointId::from_bytes([8; 32]),
                    1_000,
                    0
                )
                .unwrap(),
            PairingClaimReservation::Reserved(_)
        ));
    }
}
