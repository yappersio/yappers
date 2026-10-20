//! Pure ADR 0051 device-route generation, conflict, and expiry state.

use crate::{
    codec::CanonicalWireError,
    ids::DeviceRouteEnvelopeDigest,
    manifest::{DeviceRouteEnvelope, derive_device_route_envelope_digest},
};

/// Maximum local selection lifetime fixed by ADR 0051.
pub const DEVICE_ROUTE_SELECTION_LIFETIME_MS: u64 = 600_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRouteState {
    maximum_generation: u64,
    selected_digest: Option<DeviceRouteEnvelopeDigest>,
    selected_envelope: Option<DeviceRouteEnvelope>,
    selection_expires_at_ms: Option<u64>,
    conflict_digests: Vec<DeviceRouteEnvelopeDigest>,
    generation_observed_time_high_water_ms: u64,
    expired: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRouteStateParts {
    pub maximum_generation: u64,
    pub selected_digest: Option<DeviceRouteEnvelopeDigest>,
    pub selected_envelope: Option<DeviceRouteEnvelope>,
    pub selection_expires_at_ms: Option<u64>,
    pub conflict_digests: Vec<DeviceRouteEnvelopeDigest>,
    pub generation_observed_time_high_water_ms: u64,
    pub expired: bool,
}

impl DeviceRouteState {
    pub fn from_parts(parts: DeviceRouteStateParts) -> Result<Self, DeviceRouteStateError> {
        let state = Self {
            maximum_generation: parts.maximum_generation,
            selected_digest: parts.selected_digest,
            selected_envelope: parts.selected_envelope,
            selection_expires_at_ms: parts.selection_expires_at_ms,
            conflict_digests: parts.conflict_digests,
            generation_observed_time_high_water_ms: parts.generation_observed_time_high_water_ms,
            expired: parts.expired,
        };
        state.validate()?;
        Ok(state)
    }

    pub fn into_parts(self) -> DeviceRouteStateParts {
        DeviceRouteStateParts {
            maximum_generation: self.maximum_generation,
            selected_digest: self.selected_digest,
            selected_envelope: self.selected_envelope,
            selection_expires_at_ms: self.selection_expires_at_ms,
            conflict_digests: self.conflict_digests,
            generation_observed_time_high_water_ms: self.generation_observed_time_high_water_ms,
            expired: self.expired,
        }
    }

    #[must_use]
    pub const fn maximum_generation(&self) -> u64 {
        self.maximum_generation
    }

    #[must_use]
    pub const fn selected_digest(&self) -> Option<DeviceRouteEnvelopeDigest> {
        self.selected_digest
    }

    #[must_use]
    pub const fn selected_envelope(&self) -> Option<&DeviceRouteEnvelope> {
        self.selected_envelope.as_ref()
    }

    #[must_use]
    pub const fn selection_expires_at_ms(&self) -> Option<u64> {
        self.selection_expires_at_ms
    }

    #[must_use]
    pub fn conflict_digests(&self) -> &[DeviceRouteEnvelopeDigest] {
        &self.conflict_digests
    }

    #[must_use]
    pub const fn generation_observed_time_high_water_ms(&self) -> u64 {
        self.generation_observed_time_high_water_ms
    }

    #[must_use]
    pub const fn expired(&self) -> bool {
        self.expired
    }

    fn validate(&self) -> Result<(), DeviceRouteStateError> {
        if self.maximum_generation == 0
            || self.generation_observed_time_high_water_ms == 0
            || self.selected_digest.is_some_and(is_zero_digest)
            || self.conflict_digests.iter().copied().any(is_zero_digest)
            || self.conflict_digests.len() == 1
            || self.conflict_digests.len() > 2
            || self
                .conflict_digests
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(DeviceRouteStateError::InvalidState);
        }

        match self.conflict_digests.as_slice() {
            [] if self.expired => {
                if self.selected_digest.is_none()
                    || self.selected_envelope.is_some()
                    || self.selection_expires_at_ms.is_some()
                {
                    return Err(DeviceRouteStateError::InvalidState);
                }
            }
            [] => {
                let envelope = self
                    .selected_envelope
                    .as_ref()
                    .ok_or(DeviceRouteStateError::InvalidState)?;
                let digest = self
                    .selected_digest
                    .ok_or(DeviceRouteStateError::InvalidState)?;
                let selection_expires_at_ms = self
                    .selection_expires_at_ms
                    .ok_or(DeviceRouteStateError::InvalidState)?;
                if envelope.validate_shape().is_err()
                    || envelope.unsigned.route_generation != self.maximum_generation
                    || selection_expires_at_ms == 0
                    || selection_expires_at_ms > envelope.unsigned.expires_at_ms
                    || selection_expires_at_ms
                        > self
                            .generation_observed_time_high_water_ms
                            .saturating_add(DEVICE_ROUTE_SELECTION_LIFETIME_MS)
                    || self.generation_observed_time_high_water_ms >= selection_expires_at_ms
                    || derive_device_route_envelope_digest(envelope)? != digest
                {
                    return Err(DeviceRouteStateError::InvalidState);
                }
            }
            [_, _] => {
                if self.selected_digest.is_some()
                    || self.selected_envelope.is_some()
                    || self.selection_expires_at_ms.is_some()
                {
                    return Err(DeviceRouteStateError::InvalidState);
                }
            }
            _ => unreachable!("validated conflict cardinality"),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceRouteInstallOutcome {
    Inserted,
    Updated,
    AlreadyCurrent,
    Expired,
    Conflicted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRouteObservation {
    state: DeviceRouteState,
    expired_now: bool,
}

impl DeviceRouteObservation {
    #[must_use]
    pub const fn state(&self) -> &DeviceRouteState {
        &self.state
    }

    #[must_use]
    pub fn into_state(self) -> DeviceRouteState {
        self.state
    }

    #[must_use]
    pub const fn expired_now(&self) -> bool {
        self.expired_now
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceRouteStateError {
    #[error("device route state is invalid")]
    InvalidState,
    #[error("device route candidate is invalid")]
    InvalidRoute,
    #[error("device route observation time must be nonzero")]
    InvalidObservationTime,
    #[error("device route canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("device route generation rollback: installed {installed}, proposed {proposed}")]
    RouteGenerationRollback { installed: u64, proposed: u64 },
    #[error("device route generation {generation} is durably conflicted")]
    RouteGenerationConflicted { generation: u64 },
}

pub fn reduce_device_route_state(
    current: Option<&DeviceRouteState>,
    incoming: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<(DeviceRouteState, DeviceRouteInstallOutcome), DeviceRouteStateError> {
    if observed_now_ms == 0 {
        return Err(DeviceRouteStateError::InvalidObservationTime);
    }
    incoming
        .validate_shape()
        .map_err(|_| DeviceRouteStateError::InvalidRoute)?;
    let incoming_digest = derive_device_route_envelope_digest(incoming)?;
    let incoming_generation = incoming.unsigned.route_generation;
    let Some(current) = current else {
        let (state, expired) = first_seen_state(incoming, incoming_digest, observed_now_ms);
        return Ok((
            state,
            if expired {
                DeviceRouteInstallOutcome::Expired
            } else {
                DeviceRouteInstallOutcome::Inserted
            },
        ));
    };
    current.validate()?;

    match incoming_generation.cmp(&current.maximum_generation) {
        std::cmp::Ordering::Less => Err(DeviceRouteStateError::RouteGenerationRollback {
            installed: current.maximum_generation,
            proposed: incoming_generation,
        }),
        std::cmp::Ordering::Greater => {
            let (state, expired) = first_seen_state(incoming, incoming_digest, observed_now_ms);
            Ok((
                state,
                if expired {
                    DeviceRouteInstallOutcome::Expired
                } else {
                    DeviceRouteInstallOutcome::Updated
                },
            ))
        }
        std::cmp::Ordering::Equal => {
            transition_equal(current, incoming, incoming_digest, observed_now_ms)
        }
    }
}

pub fn observe_device_route_state(
    current: &DeviceRouteState,
    observed_now_ms: u64,
) -> Result<DeviceRouteObservation, DeviceRouteStateError> {
    if observed_now_ms == 0 {
        return Err(DeviceRouteStateError::InvalidObservationTime);
    }
    current.validate()?;
    let mut state = current.clone();
    state.generation_observed_time_high_water_ms = state
        .generation_observed_time_high_water_ms
        .max(observed_now_ms);
    let expired_now =
        !state.expired && state.conflict_digests.is_empty() && selected_route_is_expired(&state);
    if expired_now {
        state.selected_envelope = None;
        state.selection_expires_at_ms = None;
        state.expired = true;
    }
    Ok(DeviceRouteObservation { state, expired_now })
}

fn transition_equal(
    current: &DeviceRouteState,
    incoming: &DeviceRouteEnvelope,
    incoming_digest: DeviceRouteEnvelopeDigest,
    observed_now_ms: u64,
) -> Result<(DeviceRouteState, DeviceRouteInstallOutcome), DeviceRouteStateError> {
    let high_water = current
        .generation_observed_time_high_water_ms
        .max(observed_now_ms);
    if !current.conflict_digests.is_empty() {
        if current.conflict_digests.contains(&incoming_digest) {
            let mut accepted = current.clone();
            accepted.generation_observed_time_high_water_ms = high_water;
            accepted.expired |= high_water >= incoming.unsigned.expires_at_ms;
            return Ok((accepted, DeviceRouteInstallOutcome::Conflicted));
        }
        return Err(DeviceRouteStateError::RouteGenerationConflicted {
            generation: current.maximum_generation,
        });
    }

    let retained_digest = current
        .selected_digest
        .ok_or(DeviceRouteStateError::InvalidState)?;
    let observed = observe_device_route_state(current, observed_now_ms)?;
    if incoming_digest == retained_digest {
        let outcome = if observed.expired_now {
            DeviceRouteInstallOutcome::Expired
        } else {
            DeviceRouteInstallOutcome::AlreadyCurrent
        };
        return Ok((observed.state, outcome));
    }

    let incoming_expired = high_water >= incoming.unsigned.expires_at_ms;
    let mut conflict_digests = vec![retained_digest, incoming_digest];
    conflict_digests.sort_unstable();
    Ok((
        DeviceRouteState {
            maximum_generation: current.maximum_generation,
            selected_digest: None,
            selected_envelope: None,
            selection_expires_at_ms: None,
            conflict_digests,
            generation_observed_time_high_water_ms: high_water,
            expired: observed.state.expired || incoming_expired,
        },
        DeviceRouteInstallOutcome::Conflicted,
    ))
}

fn first_seen_state(
    incoming: &DeviceRouteEnvelope,
    incoming_digest: DeviceRouteEnvelopeDigest,
    observed_now_ms: u64,
) -> (DeviceRouteState, bool) {
    let expired = observed_now_ms >= incoming.unsigned.expires_at_ms;
    (
        DeviceRouteState {
            maximum_generation: incoming.unsigned.route_generation,
            selected_digest: Some(incoming_digest),
            selected_envelope: (!expired).then(|| incoming.clone()),
            selection_expires_at_ms: (!expired).then(|| {
                incoming
                    .unsigned
                    .expires_at_ms
                    .min(observed_now_ms.saturating_add(DEVICE_ROUTE_SELECTION_LIFETIME_MS))
            }),
            conflict_digests: Vec::new(),
            generation_observed_time_high_water_ms: observed_now_ms,
            expired,
        },
        expired,
    )
}

fn selected_route_is_expired(state: &DeviceRouteState) -> bool {
    match (&state.selected_envelope, state.selection_expires_at_ms) {
        (Some(envelope), Some(selection_expires_at_ms)) => {
            state.generation_observed_time_high_water_ms >= selection_expires_at_ms
                || state.generation_observed_time_high_water_ms >= envelope.unsigned.expires_at_ms
        }
        _ => state.expired,
    }
}

fn is_zero_digest(digest: DeviceRouteEnvelopeDigest) -> bool {
    digest.as_bytes() == &[0; DeviceRouteEnvelopeDigest::BYTE_LEN]
}

#[cfg(test)]
mod tests {
    use crate::{
        ids::{AccountId, DeviceId},
        manifest::{
            DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, RelayUrls,
        },
        wire::{Ed25519Signature, WireVersion},
    };

    use super::*;

    fn route(
        generation: u64,
        issued_at_ms: u64,
        expires_at_ms: u64,
        marker: u8,
    ) -> DeviceRouteEnvelope {
        DeviceRouteEnvelope {
            version: WireVersion::new(),
            unsigned: DeviceRouteUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([1; 32]),
                device_id: DeviceId::from_bytes([2; 32]),
                device_generation: 1,
                route_generation: generation,
                issued_at_ms,
                expires_at_ms,
                hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            },
            device_signature: Ed25519Signature::from_bytes([marker; 64]),
        }
    }

    #[test]
    fn device_route_state_first_fresh_and_expired() {
        let fresh = route(1, 300_000, 900_000, 1);
        let (state, outcome) = reduce_device_route_state(None, &fresh, 1_000).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Inserted);
        assert_eq!(state.selection_expires_at_ms(), Some(601_000));
        assert_eq!(state.selected_envelope(), Some(&fresh));

        let expired = route(1, 1, 100, 2);
        let (state, outcome) = reduce_device_route_state(None, &expired, 100).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Expired);
        assert!(state.expired());
        assert!(state.selected_envelope().is_none());
    }

    #[test]
    fn device_route_state_replay_never_renews_expiry_or_resurrects() {
        let candidate = route(1, 1, 600_001, 1);
        let (initial, _) = reduce_device_route_state(None, &candidate, 100).unwrap();
        let original_expiry = initial.selection_expires_at_ms();
        let (replayed, outcome) =
            reduce_device_route_state(Some(&initial), &candidate, 200).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::AlreadyCurrent);
        assert_eq!(replayed.selection_expires_at_ms(), original_expiry);

        let (expired, outcome) =
            reduce_device_route_state(Some(&replayed), &candidate, 600_001).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Expired);
        let (rollback, outcome) =
            reduce_device_route_state(Some(&expired), &candidate, 200).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::AlreadyCurrent);
        assert!(rollback.expired());
    }

    #[test]
    fn device_route_state_conflict_is_sorted_bounded_and_terminal() {
        let first = route(1, 1, 10_000, 1);
        let second = route(1, 2, 10_000, 2);
        let third = route(1, 3, 10_000, 3);
        let first_digest = derive_device_route_envelope_digest(&first).unwrap();
        let second_digest = derive_device_route_envelope_digest(&second).unwrap();
        let (initial, _) = reduce_device_route_state(None, &first, 100).unwrap();
        let (conflict, outcome) = reduce_device_route_state(Some(&initial), &second, 200).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Conflicted);
        let mut expected = vec![first_digest, second_digest];
        expected.sort_unstable();
        assert_eq!(conflict.conflict_digests(), expected);

        let (replayed, outcome) =
            reduce_device_route_state(Some(&conflict), &second, 10_000).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Conflicted);
        assert!(replayed.expired());
        assert!(matches!(
            reduce_device_route_state(Some(&replayed), &third, 10_001),
            Err(DeviceRouteStateError::RouteGenerationConflicted { generation: 1 })
        ));
    }

    #[test]
    fn device_route_state_lower_rejects_and_higher_recovers() {
        let initial_route = route(2, 1, 10_000, 1);
        let lower = route(1, 1, 10_000, 2);
        let higher = route(3, 100, 20_000, 3);
        let (initial, _) = reduce_device_route_state(None, &initial_route, 500).unwrap();
        assert!(matches!(
            reduce_device_route_state(Some(&initial), &lower, 600),
            Err(DeviceRouteStateError::RouteGenerationRollback {
                installed: 2,
                proposed: 1
            })
        ));
        let (updated, outcome) = reduce_device_route_state(Some(&initial), &higher, 200).unwrap();
        assert_eq!(outcome, DeviceRouteInstallOutcome::Updated);
        assert_eq!(updated.maximum_generation(), 3);
        assert_eq!(updated.generation_observed_time_high_water_ms(), 200);
    }

    #[test]
    fn device_route_state_observation_persists_forward_expiry() {
        let candidate = route(1, 1, 10_000, 1);
        let (initial, _) = reduce_device_route_state(None, &candidate, 100).unwrap();
        let observed = observe_device_route_state(&initial, 10_000).unwrap();
        assert!(observed.expired_now());
        assert!(observed.state().expired());
        let rollback = observe_device_route_state(observed.state(), 200).unwrap();
        assert!(!rollback.expired_now());
        assert!(rollback.state().expired());
        assert_eq!(
            rollback.state().generation_observed_time_high_water_ms(),
            10_000
        );
    }

    #[test]
    fn device_route_state_rejects_invalid_parts() {
        let invalid = DeviceRouteStateParts {
            maximum_generation: 1,
            selected_digest: None,
            selected_envelope: None,
            selection_expires_at_ms: None,
            conflict_digests: vec![DeviceRouteEnvelopeDigest::from_bytes([1; 32])],
            generation_observed_time_high_water_ms: 10,
            expired: false,
        };
        assert!(matches!(
            DeviceRouteState::from_parts(invalid),
            Err(DeviceRouteStateError::InvalidState)
        ));

        let candidate = route(1, 300_000, 900_000, 1);
        let (state, _) = reduce_device_route_state(None, &candidate, 100).unwrap();
        let mut malformed = state.clone().into_parts();
        malformed
            .selected_envelope
            .as_mut()
            .unwrap()
            .device_signature = Ed25519Signature::from_bytes([0; 64]);
        let malformed_bytes =
            postcard::to_allocvec(malformed.selected_envelope.as_ref().unwrap()).unwrap();
        malformed.selected_digest = Some(DeviceRouteEnvelopeDigest::from_bytes(
            blake3::derive_key("hub.device-route-envelope-digest.v1", &malformed_bytes),
        ));
        assert!(matches!(
            DeviceRouteState::from_parts(malformed),
            Err(DeviceRouteStateError::InvalidState)
        ));

        let mut over_cap = state.into_parts();
        over_cap.selection_expires_at_ms = Some(600_101);
        assert!(matches!(
            DeviceRouteState::from_parts(over_cap),
            Err(DeviceRouteStateError::InvalidState)
        ));
    }
}
