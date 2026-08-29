//! Durable admission state for signed, expiring device routes.

use std::{cmp::Ordering, collections::BTreeMap};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, DeviceRouteEnvelopeDigest, IrohEndpointId},
    limits::DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
    manifest::{ActiveDeviceEntry, DeviceRouteEnvelope, derive_device_route_envelope_digest},
};
use hub_crypto::verify_device_route_signature;
use hub_viewbase::{GovernanceAuthoritySnapshot, validate_complete_governance};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{
    PeerDestinationStoreError, PeerDialSelection, PreparedPeerDestinationAuthority, Store,
    StoreError, schema,
};

pub(crate) mod prepared;
pub(crate) mod state;

const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4;
const ROUTE_STATE_VALUE_VERSION: u16 = 1;
const DIGEST_BYTES: usize = DeviceRouteEnvelopeDigest::BYTE_LEN;
const ROUTE_STATE_FIXED_BYTES: usize =
    2 + 8 + 1 + DIGEST_BYTES + 4 + 8 + 1 + 2 * DIGEST_BYTES + 8 + 1;
const MAX_VALUE_BYTES: usize = ROUTE_STATE_FIXED_BYTES + DEVICE_ROUTE_ENVELOPE_BODY_BYTES;
const MAX_ROUTE_LIFETIME_MS: u64 = 600_000;
const ALLOWED_CLOCK_SKEW_MS: u64 = 300_000;

pub const MAX_DEVICE_ROUTES_PER_ACCOUNT: usize = 1_024;
pub const MAX_DEVICE_ROUTES_TOTAL: usize = 4_096;
pub const MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT: usize = 2 * 1024 * 1024;
pub const MAX_DEVICE_ROUTE_BYTES_TOTAL: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DeviceRouteSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

impl DeviceRouteSelector {
    fn validate(self) -> Result<(), DeviceRouteStoreError> {
        if self.account_id.as_bytes() == &[0; AccountId::BYTE_LEN]
            || self.device_id.as_bytes() == &[0; DeviceId::BYTE_LEN]
            || self.device_generation == 0
        {
            return Err(DeviceRouteStoreError::InvalidSelector);
        }
        Ok(())
    }
}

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

impl DeviceRouteState {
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

    fn validate(&self, selector: DeviceRouteSelector) -> Result<(), DeviceRouteStoreError> {
        if self.maximum_generation == 0
            || self.generation_observed_time_high_water_ms == 0
            || self.selected_digest.is_some_and(|digest| {
                digest.as_bytes() == &[0; DeviceRouteEnvelopeDigest::BYTE_LEN]
            })
            || self
                .conflict_digests
                .iter()
                .any(|digest| digest.as_bytes() == &[0; DeviceRouteEnvelopeDigest::BYTE_LEN])
            || self.conflict_digests.len() == 1
            || self.conflict_digests.len() > 2
            || self
                .conflict_digests
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route row shape is invalid",
            ));
        }

        match self.conflict_digests.as_slice() {
            [] if self.expired => {
                if self.selected_digest.is_none()
                    || self.selected_envelope.is_some()
                    || self.selection_expires_at_ms.is_some()
                {
                    return Err(DeviceRouteStoreError::Corrupt(
                        "expired device route tombstone is invalid",
                    ));
                }
            }
            [] => {
                let envelope =
                    self.selected_envelope
                        .as_ref()
                        .ok_or(DeviceRouteStoreError::Corrupt(
                            "selected device route is missing",
                        ))?;
                let digest = self.selected_digest.ok_or(DeviceRouteStoreError::Corrupt(
                    "selected device route digest is missing",
                ))?;
                let selection_expires_at_ms =
                    self.selection_expires_at_ms
                        .ok_or(DeviceRouteStoreError::Corrupt(
                            "selected device route expiry is missing",
                        ))?;
                if selector_from_route(envelope)? != selector
                    || envelope.unsigned.route_generation != self.maximum_generation
                    || selection_expires_at_ms == 0
                    || selection_expires_at_ms > envelope.unsigned.expires_at_ms
                    || self.generation_observed_time_high_water_ms >= selection_expires_at_ms
                    || derive_device_route_envelope_digest(envelope)? != digest
                {
                    return Err(DeviceRouteStoreError::Corrupt(
                        "selected device route row is inconsistent",
                    ));
                }
            }
            [_, _] => {
                if self.selected_digest.is_some()
                    || self.selected_envelope.is_some()
                    || self.selection_expires_at_ms.is_some()
                {
                    return Err(DeviceRouteStoreError::Corrupt(
                        "conflicted device route row retains a selection",
                    ));
                }
            }
            _ => unreachable!("validated conflict cardinality"),
        }
        Ok(())
    }

    fn expire(mut self, observed_now_ms: u64) -> Self {
        self.generation_observed_time_high_water_ms = self
            .generation_observed_time_high_water_ms
            .max(observed_now_ms);
        self.selected_envelope = None;
        self.selection_expires_at_ms = None;
        self.expired = true;
        self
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
pub struct SelectedDeviceRoute {
    endpoint_id: IrohEndpointId,
    route: DeviceRouteEnvelope,
}

impl SelectedDeviceRoute {
    #[must_use]
    pub const fn endpoint_id(&self) -> IrohEndpointId {
        self.endpoint_id
    }

    #[must_use]
    pub const fn route(&self) -> &DeviceRouteEnvelope {
        &self.route
    }
}

/// Opaque proof of one exact selected route row and exact route-table state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRouteCommitToken {
    selector: DeviceRouteSelector,
    expected_record: Vec<u8>,
    state_revision: u64,
    state_fingerprint: [u8; 32],
}

pub struct DeviceRouteRepository<'store> {
    store: &'store Store,
}

impl<'store> DeviceRouteRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// Admit one signed route against exact complete current authority.
    pub fn admit(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        route: &DeviceRouteEnvelope,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteInstallOutcome, DeviceRouteStoreError> {
        let selector = validate_route_candidate(authority, route, observed_now_ms)?;
        let digest = derive_device_route_envelope_digest(route)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        ensure_current_authority_in_write(&write, authority)?;

        let outcome;
        {
            let mut table = write
                .open_table(schema::DEVICE_ROUTES)
                .map_err(StoreError::from)?;
            let (expected_table_state, usage) = state::audit_table(&table)?;
            let key = selector_key(selector);
            let expected = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec());
            let current = expected
                .as_deref()
                .map(|encoded| decode_record(encoded, selector))
                .transpose()?;
            let (proposed, classified) =
                transition(current.as_ref(), route, digest, observed_now_ms)?;
            let proposed = encode_record(&proposed, selector)?;

            if expected.as_deref() == Some(proposed.as_slice()) {
                state::enforce_state(&table, &expected_table_state)?;
                outcome = DeviceRouteInstallOutcome::AlreadyCurrent;
            } else {
                match expected.as_ref() {
                    None => validate_insert_usage(&usage, selector.account_id, proposed.len())?,
                    Some(previous) => validate_replace_usage(
                        &usage,
                        selector.account_id,
                        previous.len(),
                        proposed.len(),
                    )?,
                }
                let proposed_table_state = state::state_after_row_change(
                    &expected_table_state,
                    key.as_slice(),
                    Some(proposed.as_slice()),
                )?;
                table
                    .insert(key.as_slice(), proposed.as_slice())
                    .map_err(StoreError::from)?;
                state::write_state(&mut table, &expected_table_state, &proposed_table_state)?;
                outcome = classified;
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    /// Return durable state for diagnostics. This does not authorize dialing.
    pub fn state(
        &self,
        selector: DeviceRouteSelector,
    ) -> Result<Option<DeviceRouteState>, DeviceRouteStoreError> {
        selector.validate()?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::DEVICE_ROUTES)
            .map_err(StoreError::from)?;
        state::audit_table(&table)?;
        table
            .get(selector_key(selector).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_record(value.value(), selector))
            .transpose()
    }

    /// Resolve stable EndpointId plus fresh mutable hints for dialing.
    pub fn selected_for_dial(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        selector: DeviceRouteSelector,
        observed_now_ms: u64,
    ) -> Result<SelectedDeviceRoute, DeviceRouteStoreError> {
        let active = validate_authority_selector(authority, selector)?;
        let endpoint_id = active.iroh_endpoint_id;
        let (route, _) =
            self.selected_with_token(authority, selector, endpoint_id, observed_now_ms)?;
        Ok(SelectedDeviceRoute { endpoint_id, route })
    }

    /// Select a fresh route and seal it to exact current authority and table state.
    ///
    /// Observing terminal expiry writes a tombstone before returning `RouteExpired`.
    pub fn selected_with_token(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        selector: DeviceRouteSelector,
        authenticated_endpoint_id: IrohEndpointId,
        observed_now_ms: u64,
    ) -> Result<(DeviceRouteEnvelope, DeviceRouteCommitToken), DeviceRouteStoreError> {
        selector.validate()?;
        let active = validate_authority_selector(authority, selector)?;
        validate_active_endpoint_uniqueness(authority)?;
        if active.iroh_endpoint_id != authenticated_endpoint_id {
            return Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch);
        }

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        ensure_current_authority_in_write(&write, authority)?;
        let selected;
        {
            let mut table = write
                .open_table(schema::DEVICE_ROUTES)
                .map_err(StoreError::from)?;
            let (expected_table_state, _) = state::audit_table(&table)?;
            let key = selector_key(selector);
            let expected = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
                .ok_or(DeviceRouteStoreError::RouteUnavailable)?;
            let current = decode_record(&expected, selector)?;
            if !current.conflict_digests.is_empty() {
                return Err(DeviceRouteStoreError::RouteGenerationConflicted {
                    generation: current.maximum_generation,
                });
            }
            if current.expired {
                return Err(DeviceRouteStoreError::RouteExpired {
                    generation: current.maximum_generation,
                });
            }
            let envelope =
                current
                    .selected_envelope
                    .as_ref()
                    .ok_or(DeviceRouteStoreError::Corrupt(
                        "selected device route is missing",
                    ))?;
            validate_stored_selection(authority, selector, envelope)?;
            if route_is_expired(&current, observed_now_ms) {
                persist_expired_route(
                    &mut table,
                    &expected_table_state,
                    selector,
                    &current,
                    observed_now_ms,
                )?;
                selected = Err(DeviceRouteStoreError::RouteExpired {
                    generation: current.maximum_generation,
                });
            } else {
                selected = Ok((
                    envelope.clone(),
                    DeviceRouteCommitToken {
                        selector,
                        expected_record: expected,
                        state_revision: expected_table_state.revision(),
                        state_fingerprint: expected_table_state.fingerprint(),
                    },
                ));
            }
        }
        write.commit().map_err(StoreError::from)?;
        selected
    }

    pub fn recheck_token(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        token: &DeviceRouteCommitToken,
        authenticated_endpoint_id: IrohEndpointId,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteEnvelope, DeviceRouteStoreError> {
        validate_token_authority(authority, token.selector, authenticated_endpoint_id)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        let checked = recheck_token_in_write(
            &write,
            authority,
            token,
            authenticated_endpoint_id,
            observed_now_ms,
        );
        write.commit().map_err(StoreError::from)?;
        checked
    }

    /// Resolve one exact current peer device for dialing in one durable write.
    ///
    /// The prepared authority owns peer governance and current-HubCard guards.
    /// This path never consults local governance for the peer account.
    pub fn resolve_peer_for_dial(
        &self,
        authority: &PreparedPeerDestinationAuthority,
        observed_now_ms: u64,
    ) -> Result<PeerDialSelection, PeerDestinationStoreError> {
        if observed_now_ms == 0 {
            return Err(DeviceRouteStoreError::InvalidObservedTime.into());
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        authority.assert_in_write(&write)?;
        let selected = resolve_peer_route_in_write(&write, authority, observed_now_ms)?;
        write.commit().map_err(StoreError::from)?;
        Ok(selected)
    }
}

pub(crate) fn recheck_token_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    token: &DeviceRouteCommitToken,
    authenticated_endpoint_id: IrohEndpointId,
    observed_now_ms: u64,
) -> Result<DeviceRouteEnvelope, DeviceRouteStoreError> {
    validate_token_authority(authority, token.selector, authenticated_endpoint_id)?;
    ensure_current_authority_in_write(write, authority)?;
    let mut table = write
        .open_table(schema::DEVICE_ROUTES)
        .map_err(StoreError::from)?;
    let (expected_table_state, _) = state::audit_table(&table)?;
    if let Some(generation) = changed_token_conflict_generation(&table, token)? {
        return Err(DeviceRouteStoreError::RouteGenerationConflicted { generation });
    }
    enforce_token_in_table(&table, token)?;
    let route_state = decode_record(&token.expected_record, token.selector)?;
    if !route_state.conflict_digests.is_empty() {
        return Err(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: route_state.maximum_generation,
        });
    }
    if route_state.expired || route_is_expired(&route_state, observed_now_ms) {
        persist_expired_route(
            &mut table,
            &expected_table_state,
            token.selector,
            &route_state,
            observed_now_ms,
        )?;
        return Err(DeviceRouteStoreError::RouteExpired {
            generation: route_state.maximum_generation,
        });
    }
    let route = route_state
        .selected_envelope
        .ok_or(DeviceRouteStoreError::RouteUnavailable)?;
    validate_stored_selection(authority, token.selector, &route)?;
    Ok(route)
}

fn changed_token_conflict_generation<T>(
    table: &T,
    token: &DeviceRouteCommitToken,
) -> Result<Option<u64>, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let Some(actual) = table
        .get(selector_key(token.selector).as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    if actual == token.expected_record {
        return Ok(None);
    }
    let current = decode_record(&actual, token.selector)?;
    Ok((!current.conflict_digests.is_empty()).then_some(current.maximum_generation))
}

fn resolve_peer_route_in_write(
    write: &WriteTransaction,
    authority: &PreparedPeerDestinationAuthority,
    observed_now_ms: u64,
) -> Result<PeerDialSelection, DeviceRouteStoreError> {
    let selector = authority.selector();
    let advertised = authority.advertised_route();
    let advertised_digest = advertised
        .map(|route| {
            let candidate =
                validate_route_candidate(authority.authority(), route, observed_now_ms)?;
            if candidate != selector {
                return Err(DeviceRouteStoreError::AuthoritySelectorMismatch);
            }
            derive_device_route_envelope_digest(route).map_err(DeviceRouteStoreError::from)
        })
        .transpose()?;

    let mut table = write
        .open_table(schema::DEVICE_ROUTES)
        .map_err(StoreError::from)?;
    let (expected_table_state, usage) = state::audit_table(&table)?;
    let key = selector_key(selector);
    let expected = table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let current = expected
        .as_deref()
        .map(|encoded| decode_record(encoded, selector))
        .transpose()?;

    let mut proposed = match advertised {
        Some(route) => {
            let digest = advertised_digest.expect("advertised route has a digest");
            match current.as_ref() {
                Some(current) if current.maximum_generation > route.unsigned.route_generation => {
                    current.clone()
                }
                current => transition(current, route, digest, observed_now_ms)?.0,
            }
        }
        None if current.is_none() => {
            state::enforce_state(&table, &expected_table_state)?;
            return Ok(PeerDialSelection::EndpointOnly {
                endpoint: authority.stable_endpoint(),
            });
        }
        None => current.expect("checked current route state exists"),
    };

    if proposed.conflict_digests.is_empty()
        && !proposed.expired
        && route_is_expired(&proposed, observed_now_ms)
    {
        proposed = proposed.expire(observed_now_ms);
    }

    let proposed_record = encode_record(&proposed, selector)?;
    let selection = if proposed.conflict_digests.is_empty() && !proposed.expired {
        let route = proposed
            .selected_envelope
            .ok_or(DeviceRouteStoreError::Corrupt(
                "fresh peer route selection is missing",
            ))?;
        validate_stored_selection(authority.authority(), selector, &route)?;
        PeerDialSelection::Selected {
            endpoint: authority.stable_endpoint(),
            route: Box::new(route),
        }
    } else {
        PeerDialSelection::EndpointOnly {
            endpoint: authority.stable_endpoint(),
        }
    };

    if expected.as_deref() == Some(proposed_record.as_slice()) {
        state::enforce_state(&table, &expected_table_state)?;
        return Ok(selection);
    }
    match expected.as_ref() {
        None => validate_insert_usage(&usage, selector.account_id, proposed_record.len())?,
        Some(previous) => validate_replace_usage(
            &usage,
            selector.account_id,
            previous.len(),
            proposed_record.len(),
        )?,
    }
    let proposed_table_state = state::state_after_row_change(
        &expected_table_state,
        key.as_slice(),
        Some(proposed_record.as_slice()),
    )?;
    table
        .insert(key.as_slice(), proposed_record.as_slice())
        .map_err(StoreError::from)?;
    state::write_state(&mut table, &expected_table_state, &proposed_table_state)?;
    Ok(selection)
}

fn persist_expired_route(
    table: &mut redb::Table<&[u8], &[u8]>,
    expected_table_state: &state::DeviceRouteTableState,
    selector: DeviceRouteSelector,
    current: &DeviceRouteState,
    observed_now_ms: u64,
) -> Result<(), DeviceRouteStoreError> {
    let expired = current.clone().expire(observed_now_ms);
    let proposed = encode_record(&expired, selector)?;
    let key = selector_key(selector);
    let proposed_table_state = state::state_after_row_change(
        expected_table_state,
        key.as_slice(),
        Some(proposed.as_slice()),
    )?;
    table
        .insert(key.as_slice(), proposed.as_slice())
        .map_err(StoreError::from)?;
    state::write_state(table, expected_table_state, &proposed_table_state)
}

fn enforce_token_in_table<T>(
    table: &T,
    token: &DeviceRouteCommitToken,
) -> Result<(), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let actual = table
        .get(selector_key(token.selector).as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    if actual.as_deref() != Some(token.expected_record.as_slice()) {
        return Err(DeviceRouteStoreError::RouteChanged);
    }
    let table_state = state::read_state(table)?;
    if table_state.revision() != token.state_revision
        || table_state.fingerprint() != token.state_fingerprint
    {
        return Err(DeviceRouteStoreError::RouteChanged);
    }
    Ok(())
}

pub(super) fn validate_route_candidate(
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<DeviceRouteSelector, DeviceRouteStoreError> {
    if observed_now_ms == 0 {
        return Err(DeviceRouteStoreError::InvalidObservedTime);
    }
    route
        .validate_shape()
        .map_err(|_| DeviceRouteStoreError::InvalidRoute)?;
    let selector = selector_from_route(route)?;
    let active = validate_authority_selector(authority, selector)?;
    verify_device_route_signature(active.signing_public_key, route)?;
    validate_active_endpoint_uniqueness(authority)?;
    if route.unsigned.issued_at_ms > observed_now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) {
        return Err(DeviceRouteStoreError::IssuedTooFarInFuture {
            issued_at_ms: route.unsigned.issued_at_ms,
            observed_now_ms,
        });
    }
    Ok(selector)
}

fn validate_stored_selection(
    authority: &GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
    route: &DeviceRouteEnvelope,
) -> Result<(), DeviceRouteStoreError> {
    if selector_from_route(route)? != selector {
        return Err(DeviceRouteStoreError::Corrupt(
            "selected device route selector is invalid",
        ));
    }
    let active = validate_authority_selector(authority, selector)?;
    verify_device_route_signature(active.signing_public_key, route).map_err(|_| {
        DeviceRouteStoreError::Corrupt("selected device route signature is invalid")
    })?;
    Ok(())
}

fn validate_token_authority(
    authority: &GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
    authenticated_endpoint_id: IrohEndpointId,
) -> Result<(), DeviceRouteStoreError> {
    let active = validate_authority_selector(authority, selector)?;
    validate_active_endpoint_uniqueness(authority)?;
    if active.iroh_endpoint_id != authenticated_endpoint_id {
        return Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch);
    }
    Ok(())
}

fn validate_authority_selector(
    authority: &GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
) -> Result<&ActiveDeviceEntry, DeviceRouteStoreError> {
    selector.validate()?;
    if selector.account_id != authority.account_id() {
        return Err(DeviceRouteStoreError::AuthoritySelectorMismatch);
    }
    authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == selector.device_id
                && entry.device_generation == selector.device_generation
        })
        .ok_or(DeviceRouteStoreError::DeviceNotActive)
}

fn validate_active_endpoint_uniqueness(
    authority: &GovernanceAuthoritySnapshot,
) -> Result<(), DeviceRouteStoreError> {
    let mut selectors = BTreeMap::new();
    let mut endpoints = BTreeMap::new();
    for entry in authority.manifest().id_body.active_devices.as_slice() {
        let selector = DeviceRouteSelector {
            account_id: authority.account_id(),
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        selector.validate()?;
        if selectors.insert(selector, ()).is_some() {
            return Err(DeviceRouteStoreError::AuthoritySelectorMismatch);
        }
        if endpoints
            .insert(entry.iroh_endpoint_id, selector)
            .is_some_and(|owner| owner != selector)
        {
            return Err(DeviceRouteStoreError::EndpointIdInUse);
        }
    }
    Ok(())
}

pub(super) fn transition(
    current: Option<&DeviceRouteState>,
    incoming: &DeviceRouteEnvelope,
    incoming_digest: DeviceRouteEnvelopeDigest,
    observed_now_ms: u64,
) -> Result<(DeviceRouteState, DeviceRouteInstallOutcome), DeviceRouteStoreError> {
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

    match incoming_generation.cmp(&current.maximum_generation) {
        Ordering::Less => Err(DeviceRouteStoreError::RouteGenerationRollback {
            installed: current.maximum_generation,
            proposed: incoming_generation,
        }),
        Ordering::Greater => {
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
        Ordering::Equal => transition_equal(current, incoming, incoming_digest, observed_now_ms),
    }
}

fn transition_equal(
    current: &DeviceRouteState,
    incoming: &DeviceRouteEnvelope,
    incoming_digest: DeviceRouteEnvelopeDigest,
    observed_now_ms: u64,
) -> Result<(DeviceRouteState, DeviceRouteInstallOutcome), DeviceRouteStoreError> {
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
        return Err(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: current.maximum_generation,
        });
    }

    let retained_digest = current
        .selected_digest
        .ok_or(DeviceRouteStoreError::Corrupt(
            "unconflicted device route digest is missing",
        ))?;
    let expiry_observed = !current.expired && route_is_expired(current, observed_now_ms);
    let expired_current = if expiry_observed {
        current.clone().expire(observed_now_ms)
    } else {
        let mut current = current.clone();
        current.generation_observed_time_high_water_ms = high_water;
        current
    };

    if incoming_digest == retained_digest {
        let outcome = if expiry_observed {
            DeviceRouteInstallOutcome::Expired
        } else {
            DeviceRouteInstallOutcome::AlreadyCurrent
        };
        return Ok((expired_current, outcome));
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
            expired: expired_current.expired || incoming_expired,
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
    let state = DeviceRouteState {
        maximum_generation: incoming.unsigned.route_generation,
        selected_digest: Some(incoming_digest),
        selected_envelope: (!expired).then(|| incoming.clone()),
        selection_expires_at_ms: (!expired).then(|| {
            incoming
                .unsigned
                .expires_at_ms
                .min(observed_now_ms.saturating_add(MAX_ROUTE_LIFETIME_MS))
        }),
        conflict_digests: Vec::new(),
        generation_observed_time_high_water_ms: observed_now_ms,
        expired,
    };
    (state, expired)
}

fn route_is_expired(state: &DeviceRouteState, observed_now_ms: u64) -> bool {
    let effective_now_ms = observed_now_ms.max(state.generation_observed_time_high_water_ms);
    match (&state.selected_envelope, state.selection_expires_at_ms) {
        (Some(envelope), Some(selection_expires_at_ms)) => {
            effective_now_ms >= selection_expires_at_ms
                || effective_now_ms >= envelope.unsigned.expires_at_ms
        }
        _ => state.expired,
    }
}

pub(super) fn selector_from_route(
    route: &DeviceRouteEnvelope,
) -> Result<DeviceRouteSelector, DeviceRouteStoreError> {
    let selector = DeviceRouteSelector {
        account_id: route.unsigned.account_id,
        device_id: route.unsigned.device_id,
        device_generation: route.unsigned.device_generation,
    };
    selector.validate()?;
    Ok(selector)
}

pub(super) fn selector_key(selector: DeviceRouteSelector) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(selector.account_id.as_bytes());
    key[AccountId::BYTE_LEN..AccountId::BYTE_LEN + DeviceId::BYTE_LEN]
        .copy_from_slice(selector.device_id.as_bytes());
    key[AccountId::BYTE_LEN + DeviceId::BYTE_LEN..]
        .copy_from_slice(&selector.device_generation.to_be_bytes());
    key
}

pub(super) fn selector_from_key(key: &[u8]) -> Result<DeviceRouteSelector, DeviceRouteStoreError> {
    if key.len() != KEY_BYTES {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route key length is invalid",
        ));
    }
    let selector = DeviceRouteSelector {
        account_id: AccountId::from_bytes(
            key[..AccountId::BYTE_LEN]
                .try_into()
                .expect("fixed account id"),
        ),
        device_id: DeviceId::from_bytes(
            key[AccountId::BYTE_LEN..AccountId::BYTE_LEN + DeviceId::BYTE_LEN]
                .try_into()
                .expect("fixed device id"),
        ),
        device_generation: u32::from_be_bytes(
            key[AccountId::BYTE_LEN + DeviceId::BYTE_LEN..]
                .try_into()
                .expect("fixed device generation"),
        ),
    };
    selector
        .validate()
        .map_err(|_| DeviceRouteStoreError::Corrupt("device route key is invalid"))?;
    Ok(selector)
}

pub(super) fn encode_record(
    state: &DeviceRouteState,
    selector: DeviceRouteSelector,
) -> Result<Vec<u8>, DeviceRouteStoreError> {
    state.validate(selector)?;
    let envelope = state
        .selected_envelope
        .as_ref()
        .map(encode_canonical_body)
        .transpose()?;
    let envelope_len = envelope.as_ref().map_or(0, Vec::len);
    if envelope_len > DEVICE_ROUTE_ENVELOPE_BODY_BYTES {
        return Err(DeviceRouteStoreError::InvalidRoute);
    }
    let mut encoded = Vec::with_capacity(ROUTE_STATE_FIXED_BYTES + envelope_len);
    encoded.extend_from_slice(&ROUTE_STATE_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&state.maximum_generation.to_be_bytes());
    encode_optional_digest(&mut encoded, state.selected_digest);
    encoded.extend_from_slice(
        &u32::try_from(envelope_len)
            .map_err(|_| DeviceRouteStoreError::InvalidRoute)?
            .to_be_bytes(),
    );
    if let Some(envelope) = envelope {
        encoded.extend_from_slice(&envelope);
    }
    encoded.extend_from_slice(&state.selection_expires_at_ms.unwrap_or(0).to_be_bytes());
    encoded.push(state.conflict_digests.len() as u8);
    for index in 0..2 {
        match state.conflict_digests.get(index) {
            Some(digest) => encoded.extend_from_slice(digest.as_bytes()),
            None => encoded.extend_from_slice(&[0; DIGEST_BYTES]),
        }
    }
    encoded.extend_from_slice(&state.generation_observed_time_high_water_ms.to_be_bytes());
    encoded.push(u8::from(state.expired));
    Ok(encoded)
}

fn encode_optional_digest(encoded: &mut Vec<u8>, digest: Option<DeviceRouteEnvelopeDigest>) {
    encoded.push(u8::from(digest.is_some()));
    match digest {
        Some(digest) => encoded.extend_from_slice(digest.as_bytes()),
        None => encoded.extend_from_slice(&[0; DIGEST_BYTES]),
    }
}

pub(super) fn decode_record(
    encoded: &[u8],
    selector: DeviceRouteSelector,
) -> Result<DeviceRouteState, DeviceRouteStoreError> {
    if encoded.len() < ROUTE_STATE_FIXED_BYTES || encoded.len() > MAX_VALUE_BYTES {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route value length is invalid",
        ));
    }
    let mut cursor = 0;
    let version = take_u16(encoded, &mut cursor)?;
    if version != ROUTE_STATE_VALUE_VERSION {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route value version is unsupported",
        ));
    }
    let maximum_generation = take_u64(encoded, &mut cursor)?;
    let selected_digest = take_optional_digest(encoded, &mut cursor)?;
    let envelope_len = take_u32(encoded, &mut cursor)? as usize;
    if envelope_len > DEVICE_ROUTE_ENVELOPE_BODY_BYTES
        || cursor
            .checked_add(envelope_len)
            .and_then(|value| value.checked_add(8 + 1 + 2 * DIGEST_BYTES + 8 + 1))
            != Some(encoded.len())
    {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route envelope length is invalid",
        ));
    }
    let selected_envelope = if envelope_len == 0 {
        None
    } else {
        let end = cursor + envelope_len;
        let route = decode_canonical_body::<DeviceRouteEnvelope>(&encoded[cursor..end])
            .map_err(|_| DeviceRouteStoreError::Corrupt("device route envelope is invalid"))?;
        cursor = end;
        Some(route)
    };
    let selection_expires_at_ms = match take_u64(encoded, &mut cursor)? {
        0 => None,
        value => Some(value),
    };
    let conflict_count = take_u8(encoded, &mut cursor)? as usize;
    if conflict_count > 2 {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route conflict count is invalid",
        ));
    }
    let mut conflict_digests = Vec::with_capacity(conflict_count);
    for index in 0..2 {
        let digest = take_digest(encoded, &mut cursor)?;
        if index < conflict_count {
            conflict_digests.push(digest);
        } else if digest.as_bytes() != &[0; DIGEST_BYTES] {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route unused conflict digest is nonzero",
            ));
        }
    }
    let generation_observed_time_high_water_ms = take_u64(encoded, &mut cursor)?;
    let expired = match take_u8(encoded, &mut cursor)? {
        0 => false,
        1 => true,
        _ => {
            return Err(DeviceRouteStoreError::Corrupt(
                "device route expiry flag is invalid",
            ));
        }
    };
    if cursor != encoded.len() {
        return Err(DeviceRouteStoreError::Corrupt(
            "device route value has trailing bytes",
        ));
    }
    let state = DeviceRouteState {
        maximum_generation,
        selected_digest,
        selected_envelope,
        selection_expires_at_ms,
        conflict_digests,
        generation_observed_time_high_water_ms,
        expired,
    };
    state.validate(selector)?;
    Ok(state)
}

fn take_u8(encoded: &[u8], cursor: &mut usize) -> Result<u8, DeviceRouteStoreError> {
    let value = *encoded.get(*cursor).ok_or(DeviceRouteStoreError::Corrupt(
        "device route value is truncated",
    ))?;
    *cursor += 1;
    Ok(value)
}

fn take_u16(encoded: &[u8], cursor: &mut usize) -> Result<u16, DeviceRouteStoreError> {
    Ok(u16::from_be_bytes(take_array(encoded, cursor)?))
}

fn take_u32(encoded: &[u8], cursor: &mut usize) -> Result<u32, DeviceRouteStoreError> {
    Ok(u32::from_be_bytes(take_array(encoded, cursor)?))
}

fn take_u64(encoded: &[u8], cursor: &mut usize) -> Result<u64, DeviceRouteStoreError> {
    Ok(u64::from_be_bytes(take_array(encoded, cursor)?))
}

fn take_digest(
    encoded: &[u8],
    cursor: &mut usize,
) -> Result<DeviceRouteEnvelopeDigest, DeviceRouteStoreError> {
    Ok(DeviceRouteEnvelopeDigest::from_bytes(take_array(
        encoded, cursor,
    )?))
}

fn take_optional_digest(
    encoded: &[u8],
    cursor: &mut usize,
) -> Result<Option<DeviceRouteEnvelopeDigest>, DeviceRouteStoreError> {
    let present = take_u8(encoded, cursor)?;
    let digest = take_digest(encoded, cursor)?;
    match present {
        0 if digest.as_bytes() == &[0; DIGEST_BYTES] => Ok(None),
        1 => Ok(Some(digest)),
        _ => Err(DeviceRouteStoreError::Corrupt(
            "device route optional digest is invalid",
        )),
    }
}

fn take_array<const N: usize>(
    encoded: &[u8],
    cursor: &mut usize,
) -> Result<[u8; N], DeviceRouteStoreError> {
    let end = cursor.checked_add(N).ok_or(DeviceRouteStoreError::Corrupt(
        "device route value is truncated",
    ))?;
    let value = encoded
        .get(*cursor..end)
        .ok_or(DeviceRouteStoreError::Corrupt(
            "device route value is truncated",
        ))?
        .try_into()
        .expect("checked fixed-width slice");
    *cursor = end;
    Ok(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AccountUsage {
    rows: usize,
    bytes: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TableUsage {
    rows: usize,
    bytes: usize,
    accounts: BTreeMap<AccountId, AccountUsage>,
}

pub(super) fn validate_insert_usage(
    usage: &TableUsage,
    account_id: AccountId,
    inserted_bytes: usize,
) -> Result<(), DeviceRouteStoreError> {
    let account = usage.accounts.get(&account_id).copied().unwrap_or_default();
    if account.rows >= MAX_DEVICE_ROUTES_PER_ACCOUNT {
        return Err(DeviceRouteStoreError::AccountRowQuotaExceeded);
    }
    if usage.rows >= MAX_DEVICE_ROUTES_TOTAL {
        return Err(DeviceRouteStoreError::GlobalRowQuotaExceeded);
    }
    validate_resulting_bytes(account.bytes, inserted_bytes, usage.bytes, inserted_bytes)
}

pub(super) fn validate_replace_usage(
    usage: &TableUsage,
    account_id: AccountId,
    removed_bytes: usize,
    inserted_bytes: usize,
) -> Result<(), DeviceRouteStoreError> {
    let account =
        usage
            .accounts
            .get(&account_id)
            .copied()
            .ok_or(DeviceRouteStoreError::Corrupt(
                "device route account usage is missing",
            ))?;
    let account_base =
        account
            .bytes
            .checked_sub(removed_bytes)
            .ok_or(DeviceRouteStoreError::Corrupt(
                "device route account byte usage underflow",
            ))?;
    let total_base =
        usage
            .bytes
            .checked_sub(removed_bytes)
            .ok_or(DeviceRouteStoreError::Corrupt(
                "device route global byte usage underflow",
            ))?;
    validate_resulting_bytes(account_base, inserted_bytes, total_base, inserted_bytes)
}

fn validate_resulting_bytes(
    account_base: usize,
    account_added: usize,
    total_base: usize,
    total_added: usize,
) -> Result<(), DeviceRouteStoreError> {
    if account_base
        .checked_add(account_added)
        .filter(|bytes| *bytes <= MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT)
        .is_none()
    {
        return Err(DeviceRouteStoreError::AccountByteQuotaExceeded);
    }
    if total_base
        .checked_add(total_added)
        .filter(|bytes| *bytes <= MAX_DEVICE_ROUTE_BYTES_TOTAL)
        .is_none()
    {
        return Err(DeviceRouteStoreError::GlobalByteQuotaExceeded);
    }
    Ok(())
}

pub(crate) fn audit_device_routes(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::DEVICE_ROUTES)
        .map_err(StoreError::from)?;
    state::audit_table(&table)
        .map(|_| ())
        .map_err(|error| match error {
            DeviceRouteStoreError::Store(error) => error,
            _ => StoreError::Corrupt("device route startup audit failed"),
        })
}

pub(crate) fn bootstrap_device_route_state(database: &redb::Database) -> Result<(), StoreError> {
    state::initialize_in_database(database).map_err(|error| match error {
        DeviceRouteStoreError::Store(error) => error,
        _ => StoreError::Corrupt("device route startup audit failed"),
    })
}

pub(crate) fn ensure_current_authority_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
) -> Result<(), DeviceRouteStoreError> {
    let snapshot = crate::governance::snapshot_in_write(write, authority.account_id())?;
    let current = validate_complete_governance(authority.account_id(), &snapshot.operations)
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?
        .authority_snapshot()
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if &current != authority {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    Ok(())
}

fn configure_durable_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), DeviceRouteStoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceRouteStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("device route selector is invalid")]
    InvalidSelector,
    #[error("device route observation time must be nonzero")]
    InvalidObservedTime,
    #[error("device route is structurally invalid")]
    InvalidRoute,
    #[error("device route canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error("device route authority no longer matches durable governance")]
    GovernanceChanged,
    #[error("device route authority does not cover this device generation")]
    DeviceNotActive,
    #[error("durable governance cannot derive current device-route authority")]
    CurrentAuthorityUnavailable,
    #[error("device route selector does not match governance authority")]
    AuthoritySelectorMismatch,
    #[error("active authority repeats one Iroh EndpointId across device selectors")]
    EndpointIdInUse,
    #[error("authenticated Iroh EndpointId does not match stable device authority")]
    AuthenticatedEndpointMismatch,
    #[error("route issued at {issued_at_ms} is too far ahead of observation {observed_now_ms}")]
    IssuedTooFarInFuture {
        issued_at_ms: u64,
        observed_now_ms: u64,
    },
    #[error("device route is unavailable")]
    RouteUnavailable,
    #[error("device route generation {generation} is expired")]
    RouteExpired { generation: u64 },
    #[error("device route changed after authorization")]
    RouteChanged,
    #[error("device route generation rollback: installed {installed}, proposed {proposed}")]
    RouteGenerationRollback { installed: u64, proposed: u64 },
    #[error("device route generation {generation} is durably conflicted")]
    RouteGenerationConflicted { generation: u64 },
    #[error("account exceeds {MAX_DEVICE_ROUTES_PER_ACCOUNT} device route rows")]
    AccountRowQuotaExceeded,
    #[error("store exceeds {MAX_DEVICE_ROUTES_TOTAL} device route rows")]
    GlobalRowQuotaExceeded,
    #[error("account exceeds {MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT} device route bytes")]
    AccountByteQuotaExceeded,
    #[error("store exceeds {MAX_DEVICE_ROUTE_BYTES_TOTAL} device route bytes")]
    GlobalByteQuotaExceeded,
    #[error("device route storage is corrupt: {0}")]
    Corrupt(&'static str),
}
