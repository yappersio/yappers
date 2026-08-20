//! Sealed route admission coupled to one exact governance transaction.

use hub_core::{
    codec::encode_canonical_body,
    manifest::{DeviceRouteEnvelope, derive_device_route_envelope_digest},
};
use hub_viewbase::GovernanceAuthoritySnapshot;
use redb::{ReadableTable, WriteTransaction};

use crate::governance::AppliedGovernanceAuthority;

use super::{
    DeviceRouteInstallOutcome, DeviceRouteSelector, DeviceRouteStoreError, decode_record,
    encode_record, ensure_current_authority_in_write, selector_key,
    state::{self, DeviceRouteTableState},
    transition, validate_insert_usage, validate_replace_usage, validate_route_candidate,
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
struct PreparedRouteAdmissionSeal;

impl PreparedRouteAdmission {
    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
}

pub(crate) struct CheckedRouteAdmission<'prepared, 'write> {
    prepared: &'prepared PreparedRouteAdmission,
    write: &'write WriteTransaction,
}

pub(crate) fn prepare_route_admission_in_read(
    read: &redb::ReadTransaction,
    authority: &GovernanceAuthoritySnapshot,
    route: &DeviceRouteEnvelope,
    observed_now_ms: u64,
) -> Result<PreparedRouteAdmission, DeviceRouteStoreError> {
    let selector = validate_route_candidate(authority, route, observed_now_ms)?;
    let route_digest = derive_device_route_envelope_digest(route)?;
    let table = read
        .open_table(crate::schema::DEVICE_ROUTES)
        .map_err(crate::StoreError::from)?;
    let (expected_state, usage) = state::audit_table(&table)?;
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
