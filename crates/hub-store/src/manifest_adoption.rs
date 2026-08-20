use hub_core::{
    codec::{CanonicalWireError, encode_canonical_body},
    ids::{AccountId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshRequest,
        derive_manifest_refresh_envelope_digest, derive_manifest_refresh_evidence_set_hash,
        derive_manifest_refresh_route_hash,
    },
};
use hub_viewbase::{
    GovernanceAuthoritySnapshot, ManifestCatalog, ManifestCatalogError, ManifestError,
    validate_complete_governance,
};
use redb::ReadableDatabase;

use crate::{
    DeviceRouteInstallOutcome, DeviceRouteSelector, DeviceRouteStoreError,
    GovernanceDeltaApplyError, GovernanceDeltaApplyOutcome, GovernanceDeltaPrepareError,
    HubCardPutOutcome, ManifestPutOutcome, ManifestStoreError, PairingBootstrapStoreError,
    PairingWriterManifestOutcome, Store, StoreError,
    device_route::{
        ensure_current_authority_in_write,
        prepared::{
            PreparedRouteAdmission, apply_checked_route_admission_in_write,
            check_route_admission_after_governance, prepare_route_admission_in_read,
        },
    },
    governance::{
        PreparedFullClosure, apply_prepared_full_closure_in_write, prepare_full_closure_in_read,
    },
    hub_card::local_route::{
        CheckedLocalRouteMutation, CheckedLocalRouteRemoval, PreparedLocalRouteMutation,
        PreparedLocalRouteRemoval, apply_checked_adopted_route_in_write,
        apply_checked_removal_in_write, check_prepared_adopted_route_in_write,
        check_prepared_removal_in_write, prepare_adopted_refresh_route_in_read,
        prepare_removal_in_read,
    },
    manifest::{
        PreparedTrustedManifestInsert, apply_checked_trusted_in_write,
        check_prepared_trusted_in_write, prepare_trusted_in_read, trusted_snapshot_in_read,
    },
    pairing_bootstrap::{
        PreparedWriterManifestTransition, apply_checked_writer_manifest_transition_in_write,
        check_prepared_writer_manifest_transition_in_write,
        prepare_writer_manifest_transition_in_read,
    },
};

/// Sealed same-account adoption prepared against one durable read snapshot.
struct PreparedSameAccountManifestAdoption {
    account_id: AccountId,
    request: ManifestRefreshRequest,
    requester_authority: GovernanceAuthoritySnapshot,
    authenticated_requester_endpoint_id: IrohEndpointId,
    advertised_responder: Option<DeviceRouteEnvelope>,
    target_manifest: DeviceManifest,
    governance: PreparedFullClosure,
    manifest: PreparedTrustedManifestInsert,
    writer: PreparedWriterManifestTransition,
    device_route: Option<PreparedRouteAdmission>,
    route: PreparedAdoptionRoute,
    digest: [u8; 32],
    _seal: PreparedSameAccountManifestAdoptionSeal,
}

struct PreparedSameAccountManifestAdoptionSeal;

enum PreparedAdoptionRoute {
    Install(Box<PreparedLocalRouteMutation>),
    Remove(Box<PreparedLocalRouteRemoval>),
}

impl PreparedAdoptionRoute {
    fn digest(&self) -> [u8; 32] {
        match self {
            Self::Install(route) => route.digest(),
            Self::Remove(route) => route.digest(),
        }
    }

    fn changed(&self) -> bool {
        match self {
            Self::Install(route) => route.changed(),
            Self::Remove(route) => route.changed(),
        }
    }
}

enum CheckedAdoptionRoute<'prepared, 'write> {
    Install(CheckedLocalRouteMutation<'prepared, 'write>),
    Remove(CheckedLocalRouteRemoval<'prepared, 'write>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameAccountDeviceRouteAdoption {
    pub selector: Option<DeviceRouteSelector>,
    pub outcome: Option<DeviceRouteInstallOutcome>,
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameAccountRouteOutcome {
    Installed(HubCardPutOutcome),
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameAccountManifestAdoption {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub governance_frontier: Vec<GovernanceOpId>,
    pub governance: GovernanceDeltaApplyOutcome,
    pub manifest: ManifestPutOutcome,
    pub writer: PairingWriterManifestOutcome,
    pub device_route: SameAccountDeviceRouteAdoption,
    pub route: SameAccountRouteOutcome,
    pub changed: bool,
}

impl Store {
    pub fn adopt_same_account_manifest(
        &self,
        request: &ManifestRefreshRequest,
        refresh: &AssembledManifestRefreshClosure,
        now_ms: u64,
    ) -> Result<SameAccountManifestAdoption, SameAccountManifestAdoptionError> {
        request.validate_shape()?;
        refresh.closure.validate_shape()?;
        validate_commitments(refresh)?;
        validate_request_refresh_binding(request, refresh)?;
        let prepared = prepare_same_account_manifest_adoption(self, request, refresh, now_ms)?;
        apply_prepared_same_account_manifest_adoption(self, &prepared, false)
    }
}

fn prepare_same_account_manifest_adoption(
    store: &Store,
    request: &ManifestRefreshRequest,
    refresh: &AssembledManifestRefreshClosure,
    now_ms: u64,
) -> Result<PreparedSameAccountManifestAdoption, SameAccountManifestAdoptionError> {
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let requester_authority = validate_requester_authority_in_read(&read, request)?;
    let governance = prepare_full_closure_in_read(
        &read,
        &refresh.envelopes,
        refresh.closure.target_governance_heads.as_slice(),
    )?;
    let target_manifest = governance.authority().manifest();
    if target_manifest.id_body.account_id != refresh.closure.responder_account
        || target_manifest.manifest_id != refresh.closure.target_manifest_id
        || target_manifest.id_body.governance_heads != refresh.closure.target_governance_heads
    {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }

    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(target_manifest, &refresh.envelopes)?;
    let validated = catalog
        .validated_manifest(target_manifest.manifest_id)
        .ok_or(SameAccountManifestAdoptionError::AuthorityMismatch)?;
    let manifest = prepare_trusted_in_read(&read, &validated)?;
    let writer = prepare_writer_manifest_transition_in_read(
        &read,
        request.unsigned.requester_account,
        request.unsigned.requester_manifest_id,
        target_manifest,
    )?;
    let device_route = refresh
        .route_card
        .unsigned
        .route
        .as_ref()
        .map(|route| prepare_route_admission_in_read(&read, governance.authority(), route, now_ms))
        .transpose()?;
    let route = prepare_adoption_route_in_read(&read, target_manifest, refresh, now_ms)?;
    drop(read);

    let mut prepared = PreparedSameAccountManifestAdoption {
        account_id: target_manifest.id_body.account_id,
        request: request.clone(),
        requester_authority,
        authenticated_requester_endpoint_id: request.unsigned.initiator_endpoint_id,
        advertised_responder: refresh.route_card.unsigned.route.clone(),
        target_manifest: target_manifest.clone(),
        governance,
        manifest,
        writer,
        device_route,
        route,
        digest: [0; 32],
        _seal: PreparedSameAccountManifestAdoptionSeal,
    };
    prepared.digest = prepared_same_account_manifest_adoption_digest(&prepared)?;
    Ok(prepared)
}

fn validate_requester_authority_in_read(
    read: &redb::ReadTransaction,
    request: &ManifestRefreshRequest,
) -> Result<GovernanceAuthoritySnapshot, SameAccountManifestAdoptionError> {
    let unsigned = &request.unsigned;
    let governance = crate::governance::snapshot_in_read(read, unsigned.requester_account)?;
    let complete = validate_complete_governance(unsigned.requester_account, &governance.operations)
        .map_err(|_| SameAccountManifestAdoptionError::AuthorityMismatch)?;
    let authority = complete
        .authority_snapshot()
        .map_err(|_| SameAccountManifestAdoptionError::AuthorityMismatch)?;
    let requester_manifest = authority.manifest();
    if requester_manifest.manifest_id != unsigned.requester_manifest_id
        || !trusted_snapshot_in_read(read, unsigned.requester_account)?
            .iter()
            .any(|trusted| trusted == requester_manifest)
    {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    let requester = requester_manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == unsigned.requester_device_id
                && entry.device_generation == unsigned.requester_device_generation
        })
        .ok_or(SameAccountManifestAdoptionError::AuthorityMismatch)?;
    if requester.iroh_endpoint_id != unsigned.initiator_endpoint_id {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    hub_crypto::verify_manifest_refresh_request_signature(requester.signing_public_key, request)?;
    if requester.iroh_endpoint_id != unsigned.initiator_endpoint_id {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    Ok(authority)
}

fn prepare_adoption_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    refresh: &AssembledManifestRefreshClosure,
    now_ms: u64,
) -> Result<PreparedAdoptionRoute, SameAccountManifestAdoptionError> {
    let account_id = refresh.closure.responder_account;
    match prepare_adopted_refresh_route_in_read(
        read,
        target_manifest,
        &refresh.route_card,
        &refresh.envelopes,
        now_ms,
    ) {
        Ok(route) => Ok(PreparedAdoptionRoute::Install(Box::new(route))),
        Err(error) if is_nonfatal_route_conflict(&error) => Ok(PreparedAdoptionRoute::Remove(
            Box::new(prepare_removal_in_read(read, account_id)?),
        )),
        Err(error) => Err(error.into()),
    }
}

fn apply_prepared_same_account_manifest_adoption(
    store: &Store,
    prepared: &PreparedSameAccountManifestAdoption,
    inject_fault: bool,
) -> Result<SameAccountManifestAdoption, SameAccountManifestAdoptionError> {
    verify_prepared_same_account_manifest_adoption(prepared)?;
    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    configure_write(&mut write)?;

    ensure_current_authority_in_write(&write, &prepared.requester_authority)?;
    let checked_manifest = check_prepared_trusted_in_write(&write, &prepared.manifest)?;
    let checked_writer =
        check_prepared_writer_manifest_transition_in_write(&write, &prepared.writer)?;
    let checked_route = match &prepared.route {
        PreparedAdoptionRoute::Install(route) => {
            CheckedAdoptionRoute::Install(check_prepared_adopted_route_in_write(&write, route)?)
        }
        PreparedAdoptionRoute::Remove(route) => {
            CheckedAdoptionRoute::Remove(check_prepared_removal_in_write(&write, route)?)
        }
    };

    let applied_governance = apply_prepared_full_closure_in_write(&write, &prepared.governance)?;
    let governance = applied_governance.outcome();
    let checked_device_route = prepared
        .device_route
        .as_ref()
        .map(|route| check_route_admission_after_governance(&applied_governance, route))
        .transpose()?;
    let manifest = apply_checked_trusted_in_write(checked_manifest)?;
    let writer = apply_checked_writer_manifest_transition_in_write(checked_writer)?;
    let device_route = checked_device_route
        .map(apply_checked_route_admission_in_write)
        .transpose()?;
    let route = match checked_route {
        CheckedAdoptionRoute::Install(route) => {
            SameAccountRouteOutcome::Installed(apply_checked_adopted_route_in_write(route)?)
        }
        CheckedAdoptionRoute::Remove(route) => {
            apply_checked_removal_in_write(route)?;
            SameAccountRouteOutcome::Removed
        }
    };

    let route_changed = prepared.route.changed();
    let changed = governance == GovernanceDeltaApplyOutcome::Applied
        || manifest == ManifestPutOutcome::Inserted
        || writer_changed(writer)
        || device_route.as_ref().is_some_and(|report| report.changed())
        || route_changed;
    if changed {
        crate::account_view::invalidate_in_write(&write, prepared.account_id)?;
    }
    if inject_fault {
        return Err(SameAccountManifestAdoptionError::InjectedWriteFault);
    }
    write.commit().map_err(StoreError::from)?;

    Ok(SameAccountManifestAdoption {
        account_id: prepared.account_id,
        manifest_id: prepared.target_manifest.manifest_id,
        governance_frontier: prepared
            .target_manifest
            .id_body
            .governance_heads
            .as_slice()
            .to_vec(),
        governance,
        manifest,
        writer,
        device_route: SameAccountDeviceRouteAdoption {
            selector: device_route.as_ref().map(|report| report.selector()),
            outcome: device_route.as_ref().map(|report| report.outcome()),
            changed: device_route.as_ref().is_some_and(|report| report.changed()),
        },
        route,
        changed,
    })
}

fn verify_prepared_same_account_manifest_adoption(
    prepared: &PreparedSameAccountManifestAdoption,
) -> Result<(), SameAccountManifestAdoptionError> {
    let unsigned = &prepared.request.unsigned;
    if prepared.target_manifest.id_body.account_id != prepared.account_id
        || unsigned.requester_account != prepared.account_id
        || unsigned.responder_account != prepared.account_id
        || prepared.requester_authority.manifest().id_body.account_id != prepared.account_id
        || prepared.authenticated_requester_endpoint_id != unsigned.initiator_endpoint_id
        || prepared.writer.account_id() != prepared.account_id
        || prepared.writer.target_manifest_id() != prepared.target_manifest.manifest_id
        || prepared.governance.authority().manifest() != &prepared.target_manifest
        || prepared
            .advertised_responder
            .as_ref()
            .is_some_and(|route| route.unsigned.account_id != prepared.account_id)
        || prepared.digest != prepared_same_account_manifest_adoption_digest(prepared)?
    {
        return Err(SameAccountManifestAdoptionError::PreparedStateChanged);
    }
    Ok(())
}

fn prepared_same_account_manifest_adoption_digest(
    prepared: &PreparedSameAccountManifestAdoption,
) -> Result<[u8; 32], SameAccountManifestAdoptionError> {
    let mut hasher =
        blake3::Hasher::new_derive_key("hub.prepared-same-account-manifest-adoption.v2");
    digest_part(&mut hasher, &encode_canonical_body(&prepared.request)?);
    digest_part(
        &mut hasher,
        prepared
            .requester_authority
            .manifest()
            .manifest_id
            .as_bytes(),
    );
    digest_part(
        &mut hasher,
        prepared.authenticated_requester_endpoint_id.as_bytes(),
    );
    digest_part(&mut hasher, prepared.governance.digest());
    digest_part(&mut hasher, prepared.manifest.digest());
    digest_part(&mut hasher, &prepared.writer.digest());
    match &prepared.device_route {
        Some(route) => digest_part(&mut hasher, route.digest()),
        None => digest_part(&mut hasher, &[]),
    }
    digest_part(&mut hasher, &prepared.route.digest());
    Ok(*hasher.finalize().as_bytes())
}

fn digest_part(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn validate_request_refresh_binding(
    request: &ManifestRefreshRequest,
    refresh: &AssembledManifestRefreshClosure,
) -> Result<(), SameAccountManifestAdoptionError> {
    let unsigned = &request.unsigned;
    let card = &refresh.route_card.unsigned;
    if unsigned.requester_account != unsigned.responder_account
        || unsigned.responder_account != refresh.closure.responder_account
        || card.account_id != unsigned.responder_account
        || card.manifest_id != refresh.closure.target_manifest_id
        || card.signer_device_id != unsigned.responder_device_id
        || card.signer_device_generation != unsigned.responder_device_generation
        || card.iroh_endpoint_id != unsigned.responder_endpoint_id
        || card.route.as_ref().is_some_and(|route| {
            route.unsigned.account_id != unsigned.responder_account
                || route.unsigned.device_id != unsigned.responder_device_id
                || route.unsigned.device_generation != unsigned.responder_device_generation
        })
    {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    Ok(())
}

fn validate_commitments(
    refresh: &AssembledManifestRefreshClosure,
) -> Result<(), SameAccountManifestAdoptionError> {
    if refresh.closure.record_count != refresh.envelopes.len() as u64
        || derive_manifest_refresh_route_hash(&refresh.route_card)? != refresh.closure.route_hash
    {
        return Err(SameAccountManifestAdoptionError::CommitmentMismatch);
    }
    let entries = refresh
        .envelopes
        .iter()
        .map(|envelope| {
            Ok(ManifestRefreshEvidenceEntry {
                governance_op_id: envelope.unsigned.governance_op_id,
                envelope_digest: derive_manifest_refresh_envelope_digest(envelope)?,
            })
        })
        .collect::<Result<Vec<_>, CanonicalWireError>>()?;
    let evidence =
        ManifestRefreshEvidenceSetHashBody::new(refresh.closure.responder_account, entries)?;
    if derive_manifest_refresh_evidence_set_hash(&evidence)? != refresh.closure.evidence_set_hash {
        return Err(SameAccountManifestAdoptionError::CommitmentMismatch);
    }
    Ok(())
}

fn is_nonfatal_route_conflict(error: &crate::HubCardStoreError) -> bool {
    matches!(
        error,
        crate::HubCardStoreError::ManifestLineageConflicted
            | crate::HubCardStoreError::RotationEpochConflicted { .. }
    )
}

fn writer_changed(outcome: PairingWriterManifestOutcome) -> bool {
    matches!(
        outcome,
        PairingWriterManifestOutcome::Advanced | PairingWriterManifestOutcome::Disabled
    )
}

fn configure_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum SameAccountManifestAdoptionError {
    #[error("manifest refresh authority does not match its request and exact governance closure")]
    AuthorityMismatch,
    #[error("manifest refresh closure commitments do not match their evidence")]
    CommitmentMismatch,
    #[error("prepared same-account adoption changed before commit")]
    PreparedStateChanged,
    #[error("injected same-account adoption write fault")]
    InjectedWriteFault,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    ManifestCatalog(#[from] ManifestCatalogError),
    #[error(transparent)]
    ManifestAuthority(#[from] ManifestError),
    #[error(transparent)]
    GovernancePrepare(#[from] GovernanceDeltaPrepareError),
    #[error(transparent)]
    GovernanceApply(#[from] GovernanceDeltaApplyError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    DeviceRoute(#[from] DeviceRouteStoreError),
    #[error(transparent)]
    Pairing(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    HubCard(#[from] crate::HubCardStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
#[path = "manifest_adoption/tests.rs"]
mod tests;
