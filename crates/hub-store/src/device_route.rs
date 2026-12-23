//! Durable admission state for signed, expiring device routes.

use std::collections::BTreeMap;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    device_route_state::{
        DeviceRouteStateError, DeviceRouteStateParts, observe_device_route_state,
        reduce_device_route_state,
    },
    ids::{AccountId, DeviceId, DeviceRouteEnvelopeDigest, IrohEndpointId},
    limits::{ALLOWED_CLOCK_SKEW_MS, DEVICE_ROUTE_ENVELOPE_BODY_BYTES},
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
#[cfg(test)]
mod tests;

const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4;
const ROUTE_STATE_VALUE_VERSION: u16 = 1;
const DIGEST_BYTES: usize = DeviceRouteEnvelopeDigest::BYTE_LEN;
const ROUTE_STATE_FIXED_BYTES: usize =
    2 + 8 + 1 + DIGEST_BYTES + 4 + 8 + 1 + 2 * DIGEST_BYTES + 8 + 1;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_VALUE_BYTES: usize = ROUTE_STATE_FIXED_BYTES + DEVICE_ROUTE_ENVELOPE_BODY_BYTES;

pub use hub_core::device_route_state::{DeviceRouteInstallOutcome, DeviceRouteState};

/// Bound label (never-brick A6/ST-01, 2026-11-29): class = live state. A new row of an account
/// first drops that account's rows whose device generation its current manifest no longer
/// lists, so the rows follow the account's active devices, never its device history.
///
/// bound: live -- routes of the active devices of held accounts; rows of unlisted generations and
/// retired peers are dropped (A6/ST-01).
pub const MAX_DEVICE_ROUTES_PER_ACCOUNT: usize = 1_024;
/// Every relationship peer's devices (a few each): decision 2026-11-22, a full friend list never
/// fills the route store. Bound label (never-brick A6): class = live state; a retired peer's
/// rows go with its retirement unless another local account still holds that peer.
///
/// bound: live -- routes of the active devices of held accounts; rows of unlisted generations and
/// retired peers are dropped (A6/ST-01).
pub const MAX_DEVICE_ROUTES_TOTAL: usize = 4 * hub_core::limits::MAX_RELATIONSHIP_PEERS;
/// bound: live -- routes of the active devices of held accounts; rows of unlisted generations and
/// retired peers are dropped (A6/ST-01).
pub const MAX_DEVICE_ROUTE_BYTES_PER_ACCOUNT: usize = 2 * 1024 * 1024;
/// bound: live -- routes of the active devices of held accounts; rows of unlisted generations and
/// retired peers are dropped (A6/ST-01).
pub const MAX_DEVICE_ROUTE_BYTES_TOTAL: usize = 128 * 1024 * 1024;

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

/// Opaque proof of one exact selected route row. Another selector's route commit never changes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRouteCommitToken {
    selector: DeviceRouteSelector,
    expected_record: Vec<u8>,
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
        let write = crate::durable_write(&self.store.database())?;
        ensure_current_authority_in_write(&write, authority)?;
        let outcome = admit_in_write(&write, authority, route, observed_now_ms)?;
        write.commit()?;
        Ok(outcome)
    }

    /// Test seam: another writer's commit to the route table that changes no row (a peer's
    /// route taken in again): it never invalidates a prepared or token-checked decision on
    /// another row.
    #[cfg(any(test, feature = "test-support"))]
    pub fn commit_foreign_change_for_test(&self) -> Result<(), DeviceRouteStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::DEVICE_ROUTES)?;
            let rows = table
                .iter()?
                .map(|entry| {
                    entry.map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
                })
                .collect::<Result<Vec<_>, _>>()?;
            for (key, value) in rows {
                table.insert(key.as_slice(), value.as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Return durable state for diagnostics. This does not authorize dialing.
    pub fn state(
        &self,
        selector: DeviceRouteSelector,
    ) -> Result<Option<DeviceRouteState>, DeviceRouteStoreError> {
        selector.validate()?;
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::DEVICE_ROUTES)?;
        table
            .get(selector_key(selector).as_slice())?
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

        let read = self.store.database().begin_read()?;
        ensure_current_authority_in_read(&read, authority)?;
        let table = read.open_table(schema::DEVICE_ROUTES)?;
        let expected = table
            .get(selector_key(selector).as_slice())?
            .map(|value| value.value().to_vec())
            .ok_or(DeviceRouteStoreError::RouteUnavailable)?;
        drop(table);
        drop(read);
        let token = DeviceRouteCommitToken {
            selector,
            expected_record: expected,
        };
        match checked_token_route(authority, &token, observed_now_ms)? {
            TokenRoute::Fresh(route) => Ok((route, token)),
            TokenRoute::Expired(_) => {
                Err(self.persist_observed_expiry(authority, &token, observed_now_ms))
            }
        }
    }

    /// Selection and recheck read only; they write only the expiry tombstone they observed, if
    /// the row is still the one they read, and return the error the dial reports.
    pub fn recheck_token(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        token: &DeviceRouteCommitToken,
        authenticated_endpoint_id: IrohEndpointId,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteEnvelope, DeviceRouteStoreError> {
        validate_token_authority(authority, token.selector, authenticated_endpoint_id)?;
        {
            let read = self.store.database().begin_read()?;
            ensure_current_authority_in_read(&read, authority)?;
            let table = read.open_table(schema::DEVICE_ROUTES)?;
            enforce_token_in_table(&table, token)?;
        }
        match checked_token_route(authority, token, observed_now_ms)? {
            TokenRoute::Fresh(route) => Ok(route),
            TokenRoute::Expired(_) => {
                Err(self.persist_observed_expiry(authority, token, observed_now_ms))
            }
        }
    }

    fn persist_observed_expiry(
        &self,
        authority: &GovernanceAuthoritySnapshot,
        token: &DeviceRouteCommitToken,
        observed_now_ms: u64,
    ) -> DeviceRouteStoreError {
        let written = (|| {
            let write = crate::durable_write(&self.store.database())?;
            let outcome = recheck_token_in_write(&write, authority, token, observed_now_ms);
            write.commit()?;
            outcome.map(drop)
        })();
        match written {
            Ok(()) => DeviceRouteStoreError::RouteChanged,
            Err(error) => error,
        }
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
        let write = crate::durable_write(&self.store.database())?;
        authority.assert_in_write(&write)?;
        let (selected, changed) = resolve_peer_route_in_write(
            &write,
            authority.authority(),
            authority.selector(),
            authority.stable_endpoint(),
            authority.advertised_route(),
            observed_now_ms,
        )?;
        // A dial that changes no route commits nothing: dropping the write aborts it, with no
        // fsync and no wait behind it for the next writer.
        if changed {
            write.commit()?;
        }
        Ok(selected)
    }

    /// Refresh-only root-evidence dial: no stale address hints, no payload
    /// delivery or mailbox grant. Expired hints fall back to the active stable
    /// endpoint while preserving the existing route tombstone/high-water logic.
    pub fn resolve_peer_refresh_for_dial(
        &self,
        authority: &crate::PreparedPeerRefreshAuthority,
        observed_now_ms: u64,
    ) -> Result<PeerDialSelection, PeerDestinationStoreError> {
        if observed_now_ms == 0 {
            return Err(DeviceRouteStoreError::InvalidObservedTime.into());
        }
        let write = crate::durable_write(&self.store.database())?;
        authority.assert_in_write(&write)?;
        let (selected, changed) = resolve_peer_route_in_write(
            &write,
            authority.authority(),
            authority.selector(),
            authority.stable_endpoint(),
            authority.advertised_route(),
            observed_now_ms,
        )?;
        // A dial that changes no route commits nothing: dropping the write aborts it, with no
        // fsync and no wait behind it for the next writer.
        if changed {
            write.commit()?;
        }
        Ok(selected)
    }

    /// Resolve one exact current peer device for account-delivery failover.
    ///
    /// A verified stable endpoint without any observed route remains eligible
    /// for Iroh address lookup. Once route state exists, an expired or
    /// conflicted generation is rejected instead of falling back to the stable
    /// endpoint.
    pub fn resolve_peer_failover_for_dial(
        &self,
        authority: &PreparedPeerDestinationAuthority,
        observed_now_ms: u64,
    ) -> Result<PeerDialSelection, PeerDestinationStoreError> {
        if observed_now_ms == 0 {
            return Err(DeviceRouteStoreError::InvalidObservedTime.into());
        }
        let write = crate::durable_write(&self.store.database())?;
        authority.assert_in_write(&write)?;
        let (selected, changed) = resolve_peer_route_in_write(
            &write,
            authority.authority(),
            authority.selector(),
            authority.stable_endpoint(),
            authority.advertised_route(),
            observed_now_ms,
        )?;
        let rejection = failover_route_rejection_in_write(&write, authority.selector())?;
        if changed {
            write.commit()?;
        }
        if let Some(rejection) = rejection {
            return Err(rejection.into());
        }
        Ok(selected)
    }
}

/// Admit a canonical route inside a caller-owned transaction.
///
/// The caller must establish the supplied authority in the same transaction.
pub(crate) fn admit_in_write(
    write: &redb::WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<DeviceRouteInstallOutcome, DeviceRouteStoreError> {
    let selector = validate_route_candidate(authority, route, observed_now_ms)?;
    let digest = derive_device_route_envelope_digest(route)?;
    let mut table = write.open_table(schema::DEVICE_ROUTES)?;
    let key = selector_key(selector);
    let expected = table
        .get(key.as_slice())?
        .map(|value| value.value().to_vec());
    if expected.is_none() {
        prune_inactive_rows(
            &mut table,
            authority.account_id(),
            &active_selectors(authority),
        )?;
    }
    let usage = state::usage(&table)?;
    let current = expected
        .as_deref()
        .map(|encoded| decode_record(encoded, selector))
        .transpose()?;
    let (proposed, classified) = transition(current.as_ref(), route, digest, observed_now_ms)?;
    let proposed = encode_record(&proposed, selector)?;
    if expected.as_deref() == Some(proposed.as_slice()) {
        return Ok(DeviceRouteInstallOutcome::AlreadyCurrent);
    }
    match expected.as_ref() {
        None => validate_insert_usage(&usage, selector.account_id, proposed.len())?,
        Some(previous) => {
            validate_replace_usage(&usage, selector.account_id, previous.len(), proposed.len())?
        }
    }
    table.insert(key.as_slice(), proposed.as_slice())?;
    Ok(classified)
}

/// Re-reads the token's row in `write` and writes its expiry tombstone when the route expired.
fn recheck_token_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    token: &DeviceRouteCommitToken,
    observed_now_ms: u64,
) -> Result<DeviceRouteEnvelope, DeviceRouteStoreError> {
    ensure_current_authority_in_write(write, authority)?;
    let mut table = write.open_table(schema::DEVICE_ROUTES)?;
    enforce_token_in_table(&table, token)?;
    match checked_token_route(authority, token, observed_now_ms)? {
        TokenRoute::Fresh(route) => Ok(route),
        TokenRoute::Expired(route_state) => {
            persist_expired_route(&mut table, token.selector, &route_state, observed_now_ms)?;
            Err(DeviceRouteStoreError::RouteExpired {
                generation: route_state.maximum_generation(),
            })
        }
    }
}

enum TokenRoute {
    Fresh(DeviceRouteEnvelope),
    Expired(DeviceRouteState),
}

/// The token's route, checked against `authority` and the clock: a conflicted or tombstoned
/// generation is an error, an expired one is returned for its tombstone.
fn checked_token_route(
    authority: &GovernanceAuthoritySnapshot,
    token: &DeviceRouteCommitToken,
    observed_now_ms: u64,
) -> Result<TokenRoute, DeviceRouteStoreError> {
    let route_state = decode_record(&token.expected_record, token.selector)?;
    if !route_state.conflict_digests().is_empty() {
        return Err(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: route_state.maximum_generation(),
        });
    }
    if route_state.expired() {
        return Err(DeviceRouteStoreError::RouteExpired {
            generation: route_state.maximum_generation(),
        });
    }
    let route = route_state
        .selected_envelope()
        .cloned()
        .ok_or(DeviceRouteStoreError::Corrupt(
            "selected device route is missing",
        ))?;
    validate_stored_selection(authority, token.selector, &route)?;
    if route_is_expired(&route_state, observed_now_ms)? {
        return Ok(TokenRoute::Expired(route_state));
    }
    Ok(TokenRoute::Fresh(route))
}

fn changed_token_conflict_generation<T>(
    table: &T,
    token: &DeviceRouteCommitToken,
) -> Result<Option<u64>, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let Some(actual) = table
        .get(selector_key(token.selector).as_slice())?
        .map(|value| value.value().to_vec())
    else {
        return Ok(None);
    };
    if actual == token.expected_record {
        return Ok(None);
    }
    let current = decode_record(&actual, token.selector)?;
    Ok((!current.conflict_digests().is_empty()).then_some(current.maximum_generation()))
}

fn resolve_peer_route_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    advertised: Option<&DeviceRouteEnvelope>,
    observed_now_ms: u64,
) -> Result<(PeerDialSelection, bool), DeviceRouteStoreError> {
    let advertised_digest = advertised
        .map(|route| {
            let candidate = validate_route_candidate(authority, route, observed_now_ms)?;
            if candidate != selector {
                return Err(DeviceRouteStoreError::AuthoritySelectorMismatch);
            }
            derive_device_route_envelope_digest(route).map_err(DeviceRouteStoreError::from)
        })
        .transpose()?;

    let mut table = write.open_table(schema::DEVICE_ROUTES)?;
    let key = selector_key(selector);
    let expected = table
        .get(key.as_slice())?
        .map(|value| value.value().to_vec());
    if expected.is_none() && advertised.is_some() {
        prune_inactive_rows(
            &mut table,
            authority.account_id(),
            &active_selectors(authority),
        )?;
    }
    let usage = state::usage(&table)?;
    let current = expected
        .as_deref()
        .map(|encoded| decode_record(encoded, selector))
        .transpose()?;

    let mut proposed = match advertised {
        Some(route) => {
            let digest = advertised_digest.expect("advertised route has a digest");
            match current.as_ref() {
                Some(current) if current.maximum_generation() > route.unsigned.route_generation => {
                    current.clone()
                }
                current => transition(current, route, digest, observed_now_ms)?.0,
            }
        }
        None if current.is_none() => {
            return Ok((
                PeerDialSelection::EndpointOnly {
                    endpoint: stable_endpoint,
                },
                false,
            ));
        }
        None => current.expect("checked current route state exists"),
    };

    if proposed.conflict_digests().is_empty()
        && !proposed.expired()
        && route_is_expired(&proposed, observed_now_ms)?
    {
        proposed = observe_device_route_state(&proposed, observed_now_ms)
            .map_err(map_route_state_error)?
            .into_state();
    }

    let proposed_record = encode_record(&proposed, selector)?;
    let selection = if proposed.conflict_digests().is_empty() && !proposed.expired() {
        let route = proposed
            .selected_envelope()
            .cloned()
            .ok_or(DeviceRouteStoreError::Corrupt(
                "fresh peer route selection is missing",
            ))?;
        validate_stored_selection(authority, selector, &route)?;
        PeerDialSelection::Selected {
            endpoint: stable_endpoint,
            route: Box::new(route),
        }
    } else {
        PeerDialSelection::EndpointOnly {
            endpoint: stable_endpoint,
        }
    };

    if expected.as_deref() == Some(proposed_record.as_slice()) {
        return Ok((selection, false));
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
    table.insert(key.as_slice(), proposed_record.as_slice())?;
    Ok((selection, true))
}

fn failover_route_rejection_in_write(
    write: &WriteTransaction,
    selector: DeviceRouteSelector,
) -> Result<Option<DeviceRouteStoreError>, DeviceRouteStoreError> {
    let table = write.open_table(schema::DEVICE_ROUTES)?;
    let Some(current) = table
        .get(selector_key(selector).as_slice())?
        .map(|value| decode_record(value.value(), selector))
        .transpose()?
    else {
        return Ok(None);
    };
    if !current.conflict_digests().is_empty() {
        return Ok(Some(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: current.maximum_generation(),
        }));
    }
    if current.expired() {
        return Ok(Some(DeviceRouteStoreError::RouteExpired {
            generation: current.maximum_generation(),
        }));
    }
    Ok(None)
}

/// The device generations `authority`'s manifest lists. Every caller passes the freshest
/// authority its write knows: `admit` and the prepared paths check it is current (or the one
/// being applied) in the same write, the dial paths assert the peer's current frontier.
pub(super) fn active_selectors(authority: &GovernanceAuthoritySnapshot) -> Vec<(DeviceId, u32)> {
    authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .map(|entry| (entry.device_id, entry.device_generation))
        .collect()
}

/// The keys and value sizes of `account`'s rows whose device generation `active` does not list:
/// such a route can never be admitted or dialled again (admission requires an active device),
/// so it is history, not state.
fn inactive_rows<T>(
    table: &T,
    account: AccountId,
    active: &[(DeviceId, u32)],
) -> Result<Vec<(Vec<u8>, usize)>, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = selector_key(DeviceRouteSelector {
        account_id: account,
        device_id: DeviceId::from_bytes([0; DeviceId::BYTE_LEN]),
        device_generation: 0,
    });
    let mut inactive = Vec::new();
    for entry in table.range(start.as_slice()..)? {
        let (key, value) = entry?;
        let key = key.value();
        if !key.starts_with(account.as_bytes()) {
            break;
        }
        // An unreadable key is the deferred audit's to repair, not this write's.
        let Ok(selector) = selector_from_key(key) else {
            continue;
        };
        if !active.contains(&(selector.device_id, selector.device_generation)) {
            inactive.push((key.to_vec(), value.value().len()));
        }
    }
    Ok(inactive)
}

/// The table's usage once `account`'s inactive rows are dropped: what a new row of that account
/// is checked against, so device history never refuses it.
pub(super) fn usage_without_inactive<T>(
    table: &T,
    account: AccountId,
    active: &[(DeviceId, u32)],
) -> Result<TableUsage, DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut usage = state::usage(table)?;
    for (_, bytes) in inactive_rows(table, account, active)? {
        usage.rows = usage.rows.saturating_sub(1);
        usage.bytes = usage.bytes.saturating_sub(bytes);
        if let Some(entry) = usage.accounts.get_mut(&account) {
            entry.rows = entry.rows.saturating_sub(1);
            entry.bytes = entry.bytes.saturating_sub(bytes);
        }
    }
    Ok(usage)
}

/// Drops `account`'s rows whose device generation `active` does not list.
pub(super) fn prune_inactive_rows(
    table: &mut redb::Table<&[u8], &[u8]>,
    account: AccountId,
    active: &[(DeviceId, u32)],
) -> Result<(), DeviceRouteStoreError> {
    for (key, _) in inactive_rows(table, account, active)? {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

/// Never-brick A6: drops every route row of `peer` once `local`'s relationship with it
/// retires, unless `peer` is itself an account of this store or another local account still
/// holds an unretired relationship with it. A route dropped here is fetched again if the peer
/// ever becomes a contact again.
pub(crate) fn remove_retired_peer_routes_in_write(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<(), StoreError> {
    let locals: Vec<AccountId> = {
        let usage = write.open_table(schema::RELATIONSHIP_USAGE)?;
        let mut locals = Vec::new();
        for entry in usage.iter()? {
            let (key, _) = entry?;
            if let Ok(bytes) = <[u8; AccountId::BYTE_LEN]>::try_from(key.value()) {
                locals.push(AccountId::from_bytes(bytes));
            }
        }
        locals
    };
    if locals.contains(&peer) {
        return Ok(());
    }
    for other in locals.into_iter().filter(|other| *other != local) {
        if crate::relationship::reservation::peer_live_in_write(write, other, peer)? {
            return Ok(());
        }
    }
    let mut table = write.open_table(schema::DEVICE_ROUTES)?;
    let mut rows = Vec::new();
    for entry in table.range(peer.as_bytes().as_slice()..)? {
        let (key, _) = entry?;
        if !key.value().starts_with(peer.as_bytes()) {
            break;
        }
        rows.push(key.value().to_vec());
    }
    for key in rows {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

fn persist_expired_route(
    table: &mut redb::Table<&[u8], &[u8]>,
    selector: DeviceRouteSelector,
    current: &DeviceRouteState,
    observed_now_ms: u64,
) -> Result<(), DeviceRouteStoreError> {
    let expired = observe_device_route_state(current, observed_now_ms)
        .map_err(map_route_state_error)?
        .into_state();
    let proposed = encode_record(&expired, selector)?;
    table.insert(selector_key(selector).as_slice(), proposed.as_slice())?;
    Ok(())
}

fn enforce_token_in_table<T>(
    table: &T,
    token: &DeviceRouteCommitToken,
) -> Result<(), DeviceRouteStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let actual = table
        .get(selector_key(token.selector).as_slice())?
        .map(|value| value.value().to_vec());
    if actual.as_deref() != Some(token.expected_record.as_slice()) {
        if let Some(generation) = changed_token_conflict_generation(table, token)? {
            return Err(DeviceRouteStoreError::RouteGenerationConflicted { generation });
        }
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
    if derive_device_route_envelope_digest(incoming)? != incoming_digest {
        return Err(DeviceRouteStoreError::InvalidRoute);
    }
    reduce_device_route_state(current, incoming, observed_now_ms).map_err(map_route_state_error)
}

fn route_is_expired(
    state: &DeviceRouteState,
    observed_now_ms: u64,
) -> Result<bool, DeviceRouteStoreError> {
    observe_device_route_state(state, observed_now_ms)
        .map(|observation| observation.expired_now())
        .map_err(map_route_state_error)
}

fn map_route_state_error(error: DeviceRouteStateError) -> DeviceRouteStoreError {
    match error {
        DeviceRouteStateError::InvalidState => {
            DeviceRouteStoreError::Corrupt("device route row shape is invalid")
        }
        DeviceRouteStateError::InvalidRoute => DeviceRouteStoreError::InvalidRoute,
        DeviceRouteStateError::InvalidObservationTime => DeviceRouteStoreError::InvalidObservedTime,
        DeviceRouteStateError::Canonical(error) => DeviceRouteStoreError::Canonical(error),
        DeviceRouteStateError::RouteGenerationRollback {
            installed,
            proposed,
        } => DeviceRouteStoreError::RouteGenerationRollback {
            installed,
            proposed,
        },
        DeviceRouteStateError::RouteGenerationConflicted { generation } => {
            DeviceRouteStoreError::RouteGenerationConflicted { generation }
        }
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
    validate_state_selector(state, selector)?;
    let envelope = state
        .selected_envelope()
        .map(encode_canonical_body)
        .transpose()?;
    let envelope_len = envelope.as_ref().map_or(0, Vec::len);
    if envelope_len > DEVICE_ROUTE_ENVELOPE_BODY_BYTES {
        return Err(DeviceRouteStoreError::InvalidRoute);
    }
    let mut encoded = Vec::with_capacity(ROUTE_STATE_FIXED_BYTES + envelope_len);
    encoded.extend_from_slice(&ROUTE_STATE_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&state.maximum_generation().to_be_bytes());
    encode_optional_digest(&mut encoded, state.selected_digest());
    encoded.extend_from_slice(
        &u32::try_from(envelope_len)
            .map_err(|_| DeviceRouteStoreError::InvalidRoute)?
            .to_be_bytes(),
    );
    if let Some(envelope) = envelope {
        encoded.extend_from_slice(&envelope);
    }
    encoded.extend_from_slice(&state.selection_expires_at_ms().unwrap_or(0).to_be_bytes());
    encoded.push(state.conflict_digests().len() as u8);
    for index in 0..2 {
        match state.conflict_digests().get(index) {
            Some(digest) => encoded.extend_from_slice(digest.as_bytes()),
            None => encoded.extend_from_slice(&[0; DIGEST_BYTES]),
        }
    }
    encoded.extend_from_slice(&state.generation_observed_time_high_water_ms().to_be_bytes());
    encoded.push(u8::from(state.expired()));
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
    let state = DeviceRouteState::from_parts(DeviceRouteStateParts {
        maximum_generation,
        selected_digest,
        selected_envelope,
        selection_expires_at_ms,
        conflict_digests,
        generation_observed_time_high_water_ms,
        expired,
    })
    .map_err(map_route_state_error)?;
    validate_state_selector(&state, selector)?;
    Ok(state)
}

fn validate_state_selector(
    state: &DeviceRouteState,
    selector: DeviceRouteSelector,
) -> Result<(), DeviceRouteStoreError> {
    if let Some(envelope) = state.selected_envelope() {
        let route_selector = selector_from_route(envelope).map_err(|_| {
            DeviceRouteStoreError::Corrupt("selected device route row selector is invalid")
        })?;
        if route_selector != selector {
            return Err(DeviceRouteStoreError::Corrupt(
                "selected device route row selector is inconsistent",
            ));
        }
    }
    Ok(())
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
    let read = database.begin_read()?;
    let table = read.open_table(schema::DEVICE_ROUTES)?;
    state::audit_table(&table)
        .map(|_| ())
        .map_err(|error| match error {
            DeviceRouteStoreError::Store(error) => error,
            _ => StoreError::Corrupt("device route startup audit failed"),
        })
}

pub(crate) fn repair_device_routes(store: &crate::Store) -> Result<(), StoreError> {
    state::repair_in_database(&store.database()).map_err(|error| match error {
        DeviceRouteStoreError::Store(error) => error,
        _ => StoreError::Corrupt("device route repair failed"),
    })
}

pub(crate) fn ensure_current_authority_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
) -> Result<(), DeviceRouteStoreError> {
    let snapshot = crate::governance::snapshot_in_write(write, authority.account_id())?;
    ensure_current_authority(authority, &snapshot.operations)
}

fn ensure_current_authority_in_read(
    read: &redb::ReadTransaction,
    authority: &GovernanceAuthoritySnapshot,
) -> Result<(), DeviceRouteStoreError> {
    let snapshot = crate::governance::snapshot_in_read(read, authority.account_id())?;
    ensure_current_authority(authority, &snapshot.operations)
}

fn ensure_current_authority(
    authority: &GovernanceAuthoritySnapshot,
    operations: &[hub_core::governance::GovernanceEnvelope],
) -> Result<(), DeviceRouteStoreError> {
    let current = validate_complete_governance(authority.account_id(), operations)
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?
        .authority_snapshot()
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if &current != authority {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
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

store_error_from_redb!(DeviceRouteStoreError);

impl DeviceRouteStoreError {
    /// Whether another writer's commit invalidated a prepared or token-checked
    /// decision after it was made: preparing it again from the current rows
    /// may succeed.
    #[must_use]
    pub const fn is_concurrent_change(&self) -> bool {
        matches!(self, Self::RouteChanged | Self::GovernanceChanged)
    }
}
