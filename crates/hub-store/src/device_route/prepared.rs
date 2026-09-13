//! Sealed route admission coupled to one exact governance transaction.

use hub_core::{
    codec::encode_canonical_body,
    ids::IrohEndpointId,
    manifest::{DeviceRouteEnvelope, derive_device_route_envelope_digest},
};
use hub_viewbase::GovernanceAuthoritySnapshot;
use redb::{ReadableTable, WriteTransaction};

use crate::{
    RoomAccountAuthoritySnapshot, account_view, governance::AppliedGovernanceAuthority,
    peer_governance, room_device_route::CurrentRoomCandidateAuthorityProof,
};

use super::{
    DeviceRouteInstallOutcome, DeviceRouteSelector, DeviceRouteStoreError, decode_record,
    encode_record, ensure_current_authority_in_write, route_is_expired, selector_key,
    state::{self, DeviceRouteTableState},
    transition, validate_authority_selector, validate_insert_usage, validate_replace_usage,
    validate_route_candidate, validate_stored_selection,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RouteAdmissionReport {
    selector: DeviceRouteSelector,
    outcome: DeviceRouteInstallOutcome,
    changed: bool,
}

impl RouteAdmissionReport {
    pub(crate) const fn selector(&self) -> DeviceRouteSelector {
        self.selector
    }

    pub(crate) const fn outcome(&self) -> DeviceRouteInstallOutcome {
        self.outcome
    }

    pub(crate) const fn changed(&self) -> bool {
        self.changed
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedRouteAdmission {
    target_authority_digest: [u8; 32],
    route_digest: [u8; 32],
    selector: DeviceRouteSelector,
    expected_record: Option<Vec<u8>>,
    proposed_record: Vec<u8>,
    expected_state: DeviceRouteTableState,
    proposed_state: DeviceRouteTableState,
    report: RouteAdmissionReport,
    digest: [u8; 32],
    _seal: PreparedRouteAdmissionSeal,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedScopedRouteSelection {
    selector: DeviceRouteSelector,
    endpoint_id: IrohEndpointId,
    route: DeviceRouteEnvelope,
    expected_record: Vec<u8>,
    expected_state: DeviceRouteTableState,
    digest: [u8; 32],
}

impl PreparedScopedRouteSelection {
    pub(crate) const fn route(&self) -> &DeviceRouteEnvelope {
        &self.route
    }

    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
}

#[derive(Clone, Debug)]
pub(crate) enum PreparedExactRouteDisposition {
    Candidate,
    RetainedHigher {
        response_generation: u64,
        retained_generation: u64,
        retained_route: Box<DeviceRouteEnvelope>,
    },
}

#[derive(Clone, Debug)]
struct PreparedRouteAdmissionSeal;

impl PreparedRouteAdmission {
    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) const fn selector(&self) -> DeviceRouteSelector {
        self.selector
    }
}

pub(crate) struct CheckedRouteAdmission<'prepared, 'write> {
    prepared: &'prepared PreparedRouteAdmission,
    write: &'write WriteTransaction,
}

/// Sealed proof that one scoped authority source was revalidated in the same
/// write transaction that will consume the canonical route state.
pub(crate) struct ScopedRouteAuthorityProof<'authority, 'write> {
    write: &'write WriteTransaction,
    authority: &'authority GovernanceAuthoritySnapshot,
    scope: ScopedRouteAuthorityScope,
    _seal: ScopedRouteAuthorityProofSeal,
}

struct ScopedRouteAuthorityProofSeal;

enum ScopedRouteAuthorityScope {
    AcceptedContact {
        local_account: hub_core::ids::AccountId,
        peer_account: hub_core::ids::AccountId,
        proposed_frontier: hub_core::peer_governance::PeerGovernanceFrontier,
    },
    Room,
    RoomCurrentCandidate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScopedCanonicalRoute {
    Absent,
    Selected(DeviceRouteEnvelope),
    Expired,
    Conflicted,
}

pub(crate) fn prepare_route_admission_in_read(
    read: &redb::ReadTransaction,
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<PreparedRouteAdmission, DeviceRouteStoreError> {
    let table = read
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    prepare_route_admission_in_table(&table, authority, route, observed_now_ms)
}

pub(crate) fn prepare_route_admission_in_write(
    write: &WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<PreparedRouteAdmission, DeviceRouteStoreError> {
    let table = write
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    prepare_route_admission_in_table(&table, authority, route, observed_now_ms)
}

fn prepare_route_admission_in_table<T: ReadableTable<&'static [u8], &'static [u8]>>(
    table: &T,
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<PreparedRouteAdmission, DeviceRouteStoreError> {
    let selector = validate_route_candidate(authority, route, observed_now_ms)?;
    let route_digest = derive_device_route_envelope_digest(route)?;
    let (expected_state, usage) = state::audit_table(table)?;
    let key = selector_key(selector);
    let expected_record = table
        .get(key.as_slice())
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec());
    let current = expected_record
        .as_deref()
        .map(|encoded| decode_record(encoded, selector))
        .transpose()?;
    let (proposed, classified) =
        transition(current.as_ref(), route, route_digest, observed_now_ms)?;
    let proposed_record = encode_record(&proposed, selector)?;
    let changed = expected_record.as_deref() != Some(proposed_record.as_slice());
    if changed {
        match expected_record.as_ref() {
            None => validate_insert_usage(&usage, selector.account_id, proposed_record.len())?,
            Some(previous) => validate_replace_usage(
                &usage,
                selector.account_id,
                previous.len(),
                proposed_record.len(),
            )?,
        }
    }
    let proposed_state = if changed {
        state::state_after_row_change(
            &expected_state,
            key.as_slice(),
            Some(proposed_record.as_slice()),
        )?
    } else {
        expected_state.clone()
    };
    let report = RouteAdmissionReport {
        selector,
        outcome: if changed {
            classified
        } else {
            DeviceRouteInstallOutcome::AlreadyCurrent
        },
        changed,
    };
    let target_authority_digest = authority_digest(authority)?;
    let mut prepared = PreparedRouteAdmission {
        target_authority_digest,
        route_digest: route_digest.into_bytes(),
        selector,
        expected_record,
        proposed_record,
        expected_state,
        proposed_state,
        report,
        digest: [0; 32],
        _seal: PreparedRouteAdmissionSeal,
    };
    prepared.digest = prepared_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn prepare_exact_route_admission_in_read(
    read: &redb::ReadTransaction,
    authority: &GovernanceAuthoritySnapshot,
    response_route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<(PreparedRouteAdmission, PreparedExactRouteDisposition), DeviceRouteStoreError> {
    let selector = validate_route_candidate(authority, response_route, observed_now_ms)?;
    let table = read
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    state::audit_table(&table)?;
    let current = table
        .get(selector_key(selector).as_slice())
        .map_err(crate::StoreError::from)?
        .map(|value| decode_record(value.value(), selector))
        .transpose()?;
    let Some(current) = current else {
        return Ok((
            prepare_route_admission_in_read(read, authority, response_route, observed_now_ms)?,
            PreparedExactRouteDisposition::Candidate,
        ));
    };
    if current.maximum_generation() <= response_route.unsigned.route_generation {
        return Ok((
            prepare_route_admission_in_read(read, authority, response_route, observed_now_ms)?,
            PreparedExactRouteDisposition::Candidate,
        ));
    }
    if !current.conflict_digests().is_empty() {
        return Err(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: current.maximum_generation(),
        });
    }
    if current.expired() || route_is_expired(&current, observed_now_ms)? {
        return Err(DeviceRouteStoreError::RouteExpired {
            generation: current.maximum_generation(),
        });
    }
    let retained = current
        .selected_envelope()
        .ok_or(DeviceRouteStoreError::Corrupt(
            "retained higher device route is missing",
        ))?;
    validate_stored_selection(authority, selector, retained)?;
    let prepared = prepare_route_admission_in_read(read, authority, retained, observed_now_ms)?;
    Ok((
        prepared,
        PreparedExactRouteDisposition::RetainedHigher {
            response_generation: response_route.unsigned.route_generation,
            retained_generation: retained.unsigned.route_generation,
            retained_route: Box::new(retained.clone()),
        },
    ))
}

pub(crate) fn prepare_scoped_route_selection_in_read(
    read: &redb::ReadTransaction,
    authority: &GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
    endpoint_id: IrohEndpointId,
    observed_now_ms: u64,
) -> Result<PreparedScopedRouteSelection, DeviceRouteStoreError> {
    let active = validate_authority_selector(authority, selector)?;
    if active.iroh_endpoint_id != endpoint_id {
        return Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch);
    }
    let table = read
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    let (expected_state, _) = state::audit_table(&table)?;
    let expected_record = table
        .get(selector_key(selector).as_slice())
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec())
        .ok_or(DeviceRouteStoreError::RouteUnavailable)?;
    let current = decode_record(&expected_record, selector)?;
    if !current.conflict_digests().is_empty() {
        return Err(DeviceRouteStoreError::RouteGenerationConflicted {
            generation: current.maximum_generation(),
        });
    }
    if current.expired() || route_is_expired(&current, observed_now_ms)? {
        return Err(DeviceRouteStoreError::RouteExpired {
            generation: current.maximum_generation(),
        });
    }
    let route = current
        .selected_envelope()
        .cloned()
        .ok_or(DeviceRouteStoreError::Corrupt(
            "scoped selected device route is missing",
        ))?;
    validate_stored_selection(authority, selector, &route)?;
    let mut prepared = PreparedScopedRouteSelection {
        selector,
        endpoint_id,
        route,
        expected_record,
        expected_state,
        digest: [0; 32],
    };
    prepared.digest = scoped_selection_digest(&prepared)?;
    Ok(prepared)
}

fn scoped_selection_digest(
    prepared: &PreparedScopedRouteSelection,
) -> Result<[u8; 32], DeviceRouteStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-scoped-route-selection.v1");
    hasher.update(prepared.selector.account_id.as_bytes());
    hasher.update(prepared.selector.device_id.as_bytes());
    hasher.update(&prepared.selector.device_generation.to_be_bytes());
    hasher.update(prepared.endpoint_id.as_bytes());
    hasher.update(&prepared.expected_state.revision().to_be_bytes());
    hasher.update(&prepared.expected_state.fingerprint());
    hasher.update(&(prepared.expected_record.len() as u64).to_be_bytes());
    hasher.update(&prepared.expected_record);
    hasher.update(derive_device_route_envelope_digest(&prepared.route)?.as_bytes());
    Ok(*hasher.finalize().as_bytes())
}

pub(crate) fn check_route_admission_after_governance<'prepared, 'governance, 'write>(
    applied: &AppliedGovernanceAuthority<'governance, 'write>,
    prepared: &'prepared PreparedRouteAdmission,
) -> Result<CheckedRouteAdmission<'prepared, 'write>, DeviceRouteStoreError> {
    if authority_digest(applied.authority())? != prepared.target_authority_digest {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    check_prepared_in_write(applied.write(), applied.authority(), prepared)
}

pub(crate) fn check_route_admission_in_write<'prepared, 'write>(
    write: &'write WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    prepared: &'prepared PreparedRouteAdmission,
) -> Result<CheckedRouteAdmission<'prepared, 'write>, DeviceRouteStoreError> {
    ensure_current_authority_in_write(write, authority)?;
    if authority_digest(authority)? != prepared.target_authority_digest {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    check_prepared_in_write(write, authority, prepared)
}

pub(crate) fn prove_accepted_contact_route_authority_in_write<'authority, 'write>(
    write: &'write WriteTransaction,
    local_account: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
    governance: &peer_governance::PreparedPeerGovernanceDelta,
    authority: &'authority GovernanceAuthoritySnapshot,
) -> Result<ScopedRouteAuthorityProof<'authority, 'write>, DeviceRouteStoreError> {
    account_view::require_accepted_contact_in_write(write, local_account, peer_account)
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if governance.local_account() != local_account
        || governance.peer_account() != peer_account
        || authority.account_id() != peer_account
        || governance.proposed_manifest() != authority.manifest()
    {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    Ok(ScopedRouteAuthorityProof {
        write,
        authority,
        scope: ScopedRouteAuthorityScope::AcceptedContact {
            local_account,
            peer_account,
            proposed_frontier: governance.proposed_frontier().clone(),
        },
        _seal: ScopedRouteAuthorityProofSeal,
    })
}

pub(crate) fn prove_room_route_authority_in_write<'authority, 'write>(
    write: &'write WriteTransaction,
    room_authority: &RoomAccountAuthoritySnapshot,
    authority: &'authority GovernanceAuthoritySnapshot,
) -> Result<ScopedRouteAuthorityProof<'authority, 'write>, DeviceRouteStoreError> {
    let core = crate::room_core::read_in_write(write, room_authority.room_id())
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?
        .ok_or(DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if core.revision != room_authority.room_revision() {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    crate::room_authority_guard::assert_room_account_in_write(
        write,
        room_authority.local_account_id(),
        room_authority.room_id(),
        room_authority.foreign_account_id(),
        room_authority
            .authority()
            .governance()
            .reduction()
            .governance_heads
            .as_slice(),
        &room_authority.authority_guard(),
    )
    .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    let scoped_authority = room_authority
        .authority()
        .governance()
        .authority_snapshot()
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if authority_digest(&scoped_authority)? != authority_digest(authority)? {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    Ok(ScopedRouteAuthorityProof {
        write,
        authority,
        scope: ScopedRouteAuthorityScope::Room,
        _seal: ScopedRouteAuthorityProofSeal,
    })
}

/// Converts one exact current-candidate capability into the canonical route
/// scope proof consumed below. The capability is constructible only after the
/// current room candidate, membership, and durable foreign authority guard
/// have been revalidated in this same write transaction.
pub(crate) fn prove_current_room_candidate_route_authority_in_write<'authority, 'write>(
    proof: CurrentRoomCandidateAuthorityProof<'_, '_, 'write>,
    authority: &'authority GovernanceAuthoritySnapshot,
) -> Result<ScopedRouteAuthorityProof<'authority, 'write>, DeviceRouteStoreError> {
    if !proof.matches_current_scope() {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    let scoped_authority = proof
        .authority()
        .authority()
        .governance()
        .authority_snapshot()
        .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
    if authority_digest(&scoped_authority)? != authority_digest(authority)? {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    Ok(ScopedRouteAuthorityProof {
        write: proof.write(),
        authority,
        scope: ScopedRouteAuthorityScope::RoomCurrentCandidate,
        _seal: ScopedRouteAuthorityProofSeal,
    })
}

/// Checks a prepared route only after a scoped authority source has been
/// atomically revalidated by one of the sealed proof constructors above.
pub(crate) fn check_route_admission_for_scoped_authority_in_write<'prepared, 'write>(
    proof: &ScopedRouteAuthorityProof<'_, 'write>,
    prepared: &'prepared PreparedRouteAdmission,
) -> Result<CheckedRouteAdmission<'prepared, 'write>, DeviceRouteStoreError> {
    validate_scoped_proof_for_use(proof)?;
    if authority_digest(proof.authority)? != prepared.target_authority_digest {
        return Err(DeviceRouteStoreError::GovernanceChanged);
    }
    check_prepared_in_write(proof.write, proof.authority, prepared)
}

pub(crate) fn selected_route_for_scoped_authority_in_write(
    proof: &ScopedRouteAuthorityProof<'_, '_>,
    selector: DeviceRouteSelector,
    endpoint_id: IrohEndpointId,
    observed_now_ms: u64,
) -> Result<ScopedCanonicalRoute, DeviceRouteStoreError> {
    validate_scoped_proof_for_use(proof)?;
    let active = validate_authority_selector(proof.authority, selector)?;
    if active.iroh_endpoint_id != endpoint_id {
        return Err(DeviceRouteStoreError::AuthenticatedEndpointMismatch);
    }
    let table = proof
        .write
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    state::audit_table(&table)?;
    let Some(record) = table
        .get(selector_key(selector).as_slice())
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec())
    else {
        return Ok(ScopedCanonicalRoute::Absent);
    };
    let current = decode_record(&record, selector)?;
    if !current.conflict_digests().is_empty() {
        return Ok(ScopedCanonicalRoute::Conflicted);
    }
    if current.expired() || route_is_expired(&current, observed_now_ms)? {
        return Ok(ScopedCanonicalRoute::Expired);
    }
    let route = current
        .selected_envelope()
        .ok_or(DeviceRouteStoreError::Corrupt(
            "selected device route is missing",
        ))?;
    validate_stored_selection(proof.authority, selector, route)?;
    Ok(ScopedCanonicalRoute::Selected(route.clone()))
}

fn validate_scoped_proof_for_use(
    proof: &ScopedRouteAuthorityProof<'_, '_>,
) -> Result<(), DeviceRouteStoreError> {
    match &proof.scope {
        ScopedRouteAuthorityScope::AcceptedContact {
            local_account,
            peer_account,
            proposed_frontier,
        } => {
            let current =
                peer_governance::frontier_in_write(proof.write, *local_account, *peer_account)
                    .map_err(|_| DeviceRouteStoreError::CurrentAuthorityUnavailable)?
                    .ok_or(DeviceRouteStoreError::CurrentAuthorityUnavailable)?;
            if &current != proposed_frontier {
                return Err(DeviceRouteStoreError::GovernanceChanged);
            }
        }
        ScopedRouteAuthorityScope::Room | ScopedRouteAuthorityScope::RoomCurrentCandidate => {}
    }
    Ok(())
}

fn check_prepared_in_write<'prepared, 'write>(
    write: &'write WriteTransaction,
    authority: &GovernanceAuthoritySnapshot,
    prepared: &'prepared PreparedRouteAdmission,
) -> Result<CheckedRouteAdmission<'prepared, 'write>, DeviceRouteStoreError> {
    if prepared.digest != prepared_digest(prepared)
        || prepared.report.selector != prepared.selector
        || prepared.report.changed
            != (prepared.expected_record.as_deref() != Some(prepared.proposed_record.as_slice()))
        || authority_digest(authority)? != prepared.target_authority_digest
    {
        return Err(DeviceRouteStoreError::Corrupt(
            "prepared device route admission is invalid",
        ));
    }
    let table = write
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    state::enforce_state(&table, &prepared.expected_state)?;
    let actual = table
        .get(selector_key(prepared.selector).as_slice())
        .map_err(crate::StoreError::from)?
        .map(|value| value.value().to_vec());
    if actual != prepared.expected_record {
        return Err(DeviceRouteStoreError::RouteChanged);
    }
    Ok(CheckedRouteAdmission { prepared, write })
}

pub(crate) fn apply_checked_route_admission_in_write(
    checked: CheckedRouteAdmission<'_, '_>,
) -> Result<RouteAdmissionReport, DeviceRouteStoreError> {
    let prepared = checked.prepared;
    if !prepared.report.changed {
        return Ok(prepared.report);
    }
    let mut table = checked
        .write
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    table
        .insert(
            selector_key(prepared.selector).as_slice(),
            prepared.proposed_record.as_slice(),
        )
        .map_err(crate::StoreError::from)?;
    state::write_state(
        &mut table,
        &prepared.expected_state,
        &prepared.proposed_state,
    )?;
    Ok(prepared.report)
}

fn authority_digest(
    authority: &GovernanceAuthoritySnapshot,
) -> Result<[u8; 32], DeviceRouteStoreError> {
    let canonical = encode_canonical_body(authority.manifest())?;
    Ok(*blake3::hash(&canonical).as_bytes())
}

fn prepared_digest(prepared: &PreparedRouteAdmission) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-device-route-admission.v1");
    hasher.update(&prepared.target_authority_digest);
    hasher.update(&prepared.route_digest);
    hasher.update(prepared.selector.account_id.as_bytes());
    hasher.update(prepared.selector.device_id.as_bytes());
    hasher.update(&prepared.selector.device_generation.to_be_bytes());
    update_optional_bytes(&mut hasher, prepared.expected_record.as_deref());
    update_bytes(&mut hasher, &prepared.proposed_record);
    hasher.update(&prepared.expected_state.revision().to_be_bytes());
    hasher.update(&prepared.expected_state.fingerprint());
    hasher.update(&prepared.proposed_state.revision().to_be_bytes());
    hasher.update(&prepared.proposed_state.fingerprint());
    hasher.update(&[match prepared.report.outcome {
        DeviceRouteInstallOutcome::Inserted => 1,
        DeviceRouteInstallOutcome::Updated => 2,
        DeviceRouteInstallOutcome::AlreadyCurrent => 3,
        DeviceRouteInstallOutcome::Expired => 4,
        DeviceRouteInstallOutcome::Conflicted => 5,
    }]);
    hasher.update(&[u8::from(prepared.report.changed)]);
    *hasher.finalize().as_bytes()
}

fn update_optional_bytes(hasher: &mut blake3::Hasher, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            hasher.update(&[1]);
            update_bytes(hasher, bytes);
        }
        None => {
            hasher.update(&[0]);
        }
    };
}

fn update_bytes(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

#[cfg(test)]
mod tests;
