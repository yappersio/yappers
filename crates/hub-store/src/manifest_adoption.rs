use hub_core::{
    codec::{CanonicalWireError, encode_canonical_body},
    ids::{AccountId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{DeviceManifest, TransportBinding},
    manifest_refresh::{
        AssembledManifestRefreshClosure, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshRequest,
        derive_manifest_refresh_envelope_digest, derive_manifest_refresh_evidence_set_hash,
        derive_manifest_refresh_route_hash,
    },
};
use hub_viewbase::{ManifestCatalog, ManifestCatalogError, ManifestError};
use redb::ReadableDatabase;

use crate::{
    GovernanceDeltaApplyError, GovernanceDeltaApplyOutcome, GovernanceDeltaPrepareError,
    HubCardPutOutcome, ManifestPutOutcome, ManifestStoreError, PairingBootstrapStoreError,
    PairingWriterManifestOutcome, Store, StoreError, TransportBindingCommitToken,
    TransportBindingSelector, TransportBindingStoreError,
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
        CheckedWriterManifestTransition, PreparedWriterManifestTransition,
        apply_checked_writer_manifest_transition_in_write,
        check_prepared_writer_manifest_transition_in_write,
        prepare_writer_manifest_transition_in_read,
    },
    transport_binding::{
        enforce_commit_token_for_binding,
        prepared::{
            PreparedTransportAdoptionBatch, TransportAdoptionBatchReport,
            TransportAdoptionConflict, TransportAdoptionRowOutcome,
            TransportAdoptionSelectorOutcome, apply_checked_transport_adoption_batch_in_write,
            check_transport_adoption_after_governance, prepare_transport_adoption_batch_in_read,
        },
        recheck_commit_token_in_read,
    },
};

/// Sealed same-account adoption prepared against one durable read snapshot.
struct PreparedSameAccountManifestAdoption {
    account_id: AccountId,
    request: ManifestRefreshRequest,
    requester_token: TransportBindingCommitToken,
    requester_binding: TransportBinding,
    advertised_responder: TransportBinding,
    target_manifest: DeviceManifest,
    governance: PreparedFullClosure,
    manifest: PreparedTrustedManifestInsert,
    writer: PreparedWriterManifestTransition,
    transport: PreparedTransportAdoptionBatch,
    route: PreparedAdoptionRoute,
    digest: [u8; 32],
    _seal: PreparedSameAccountManifestAdoptionSeal,
}

struct PreparedSameAccountManifestAdoptionSeal;

enum PreparedAdoptionRoute {
    Install(PreparedLocalRouteMutation),
    Remove(PreparedLocalRouteRemoval),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameAccountTransportRowOutcome {
    Inserted,
    Updated,
    Resolved,
    AlreadyCurrent,
    RetainedNewer,
    Conflicted,
    EndpointConflicted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SameAccountTransportSelectorOutcome {
    pub selector: TransportBindingSelector,
    pub outcome: SameAccountTransportRowOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SameAccountTransportConflict {
    Generation {
        selector: TransportBindingSelector,
        generation: u32,
    },
    ResponderEndpoint {
        selector: TransportBindingSelector,
        generation: u32,
        endpoint_id: IrohEndpointId,
        owner: TransportBindingSelector,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SameAccountTransportAdoption {
    pub baseline_outcomes: Vec<SameAccountTransportSelectorOutcome>,
    pub responder_outcome: SameAccountTransportSelectorOutcome,
    pub conflicts: Vec<SameAccountTransportConflict>,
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
    pub transport: SameAccountTransportAdoption,
    pub route: SameAccountRouteOutcome,
    pub changed: bool,
}

impl Store {
    pub fn adopt_same_account_manifest(
        &self,
        request: &ManifestRefreshRequest,
        requester_token: &TransportBindingCommitToken,
        refresh: &AssembledManifestRefreshClosure,
        now_ms: u64,
    ) -> Result<SameAccountManifestAdoption, SameAccountManifestAdoptionError> {
        request.validate_shape()?;
        refresh.closure.validate_shape()?;
        validate_commitments(refresh)?;
        validate_request_refresh_binding(request, refresh)?;
        let prepared = prepare_same_account_manifest_adoption(
            self,
            request,
            requester_token,
            refresh,
            now_ms,
        )?;
        apply_prepared_same_account_manifest_adoption(self, &prepared, false)
    }
}

fn prepare_same_account_manifest_adoption(
    store: &Store,
    request: &ManifestRefreshRequest,
    requester_token: &TransportBindingCommitToken,
    refresh: &AssembledManifestRefreshClosure,
    now_ms: u64,
) -> Result<PreparedSameAccountManifestAdoption, SameAccountManifestAdoptionError> {
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let requester_binding = validate_requester_authority_in_read(&read, request, requester_token)?;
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
    let transport = prepare_transport_adoption_batch_in_read(
        &read,
        governance.authority(),
        &refresh.route_card.unsigned.transport_binding,
    )?;
    let route =
        prepare_adoption_route_in_read(&read, target_manifest, refresh, &transport, now_ms)?;
    drop(read);

    let mut prepared = PreparedSameAccountManifestAdoption {
        account_id: target_manifest.id_body.account_id,
        request: request.clone(),
        requester_token: requester_token.clone(),
        requester_binding,
        advertised_responder: refresh.route_card.unsigned.transport_binding.clone(),
        target_manifest: target_manifest.clone(),
        governance,
        manifest,
        writer,
        transport,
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
    requester_token: &TransportBindingCommitToken,
) -> Result<TransportBinding, SameAccountManifestAdoptionError> {
    let unsigned = &request.unsigned;
    let selector = TransportBindingSelector {
        account_id: unsigned.requester_account,
        device_id: unsigned.requester_device_id,
        device_generation: unsigned.requester_device_generation,
    };
    if requester_token.selector() != selector {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    let requester_manifest = trusted_snapshot_in_read(read, unsigned.requester_account)?
        .into_iter()
        .find(|manifest| manifest.manifest_id == unsigned.requester_manifest_id)
        .ok_or(SameAccountManifestAdoptionError::AuthorityMismatch)?;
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
    hub_crypto::verify_manifest_refresh_request_signature(requester.signing_public_key, request)?;
    let selected = recheck_commit_token_in_read(read, requester_token)?;
    if selected.unsigned.account_id != unsigned.requester_account
        || selected.unsigned.device_id != unsigned.requester_device_id
        || selected.unsigned.device_generation != unsigned.requester_device_generation
        || selected.unsigned.iroh_endpoint_id != unsigned.initiator_endpoint_id
    {
        return Err(SameAccountManifestAdoptionError::AuthorityMismatch);
    }
    Ok(selected)
}

fn prepare_adoption_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    refresh: &AssembledManifestRefreshClosure,
    transport: &PreparedTransportAdoptionBatch,
    now_ms: u64,
) -> Result<PreparedAdoptionRoute, SameAccountManifestAdoptionError> {
    let account_id = refresh.closure.responder_account;
    if responder_binding_is_selected(transport.responder_outcome().outcome) {
        match prepare_adopted_refresh_route_in_read(
            read,
            target_manifest,
            &refresh.route_card,
            &refresh.envelopes,
            now_ms,
        ) {
            Ok(route) => Ok(PreparedAdoptionRoute::Install(route)),
            Err(error) if is_nonfatal_route_conflict(&error) => Ok(PreparedAdoptionRoute::Remove(
                prepare_removal_in_read(read, account_id)?,
            )),
            Err(error) => Err(error.into()),
        }
    } else {
        Ok(PreparedAdoptionRoute::Remove(prepare_removal_in_read(
            read, account_id,
        )?))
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

    enforce_commit_token_for_binding(
        &write,
        &prepared.requester_token,
        &prepared.requester_binding,
    )?;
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
    let checked_transport =
        check_transport_adoption_after_governance(&applied_governance, &prepared.transport)?;
    let manifest = apply_checked_trusted_in_write(checked_manifest)?;
    let writer = apply_checked_writer_manifest_transition_in_write(checked_writer)?;
    let transport = apply_checked_transport_adoption_batch_in_write(checked_transport)?;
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
        || transport.changed()
        || route_changed;
    if changed {
        crate::account_view::invalidate_in_write(&write, prepared.account_id)?;
    }
    if inject_fault {
        return Err(SameAccountManifestAdoptionError::InjectedWriteFault);
    }
    drop(applied_governance);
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
        transport: map_transport_report(transport),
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
        || prepared.requester_token.selector().account_id != prepared.account_id
        || prepared.writer.account_id() != prepared.account_id
        || prepared.writer.target_manifest_id() != prepared.target_manifest.manifest_id
        || prepared.governance.authority().manifest() != &prepared.target_manifest
        || prepared.advertised_responder.unsigned.account_id != prepared.account_id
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
    digest_part(&mut hasher, &prepared.requester_token.digest());
    digest_part(
        &mut hasher,
        &encode_canonical_body(&prepared.requester_binding)?,
    );
    digest_part(&mut hasher, prepared.governance.digest());
    digest_part(&mut hasher, prepared.manifest.digest());
    digest_part(&mut hasher, &prepared.writer.digest());
    digest_part(&mut hasher, prepared.transport.digest());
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
    let responder = &card.transport_binding.unsigned;
    if unsigned.requester_account != unsigned.responder_account
        || unsigned.responder_account != refresh.closure.responder_account
        || card.account_id != unsigned.responder_account
        || card.manifest_id != refresh.closure.target_manifest_id
        || responder.account_id != unsigned.responder_account
        || responder.device_id != unsigned.responder_device_id
        || responder.device_generation != unsigned.responder_device_generation
        || responder.iroh_endpoint_id != unsigned.responder_endpoint_id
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

fn responder_binding_is_selected(outcome: TransportAdoptionRowOutcome) -> bool {
    matches!(
        outcome,
        TransportAdoptionRowOutcome::Inserted
            | TransportAdoptionRowOutcome::Updated
            | TransportAdoptionRowOutcome::Resolved
            | TransportAdoptionRowOutcome::AlreadyCurrent
    )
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

fn map_transport_report(report: TransportAdoptionBatchReport) -> SameAccountTransportAdoption {
    SameAccountTransportAdoption {
        baseline_outcomes: report
            .baseline_outcomes()
            .iter()
            .copied()
            .map(map_transport_outcome)
            .collect(),
        responder_outcome: map_transport_outcome(report.responder_outcome()),
        conflicts: report
            .conflicts()
            .iter()
            .map(map_transport_conflict)
            .collect(),
        changed: report.changed(),
    }
}

fn map_transport_outcome(
    outcome: TransportAdoptionSelectorOutcome,
) -> SameAccountTransportSelectorOutcome {
    SameAccountTransportSelectorOutcome {
        selector: outcome.selector,
        outcome: match outcome.outcome {
            TransportAdoptionRowOutcome::Inserted => SameAccountTransportRowOutcome::Inserted,
            TransportAdoptionRowOutcome::Updated => SameAccountTransportRowOutcome::Updated,
            TransportAdoptionRowOutcome::Resolved => SameAccountTransportRowOutcome::Resolved,
            TransportAdoptionRowOutcome::AlreadyCurrent => {
                SameAccountTransportRowOutcome::AlreadyCurrent
            }
            TransportAdoptionRowOutcome::RetainedNewer => {
                SameAccountTransportRowOutcome::RetainedNewer
            }
            TransportAdoptionRowOutcome::Conflicted => SameAccountTransportRowOutcome::Conflicted,
            TransportAdoptionRowOutcome::EndpointConflicted => {
                SameAccountTransportRowOutcome::EndpointConflicted
            }
        },
    }
}

fn map_transport_conflict(conflict: &TransportAdoptionConflict) -> SameAccountTransportConflict {
    match conflict {
        TransportAdoptionConflict::Generation {
            selector,
            generation,
        } => SameAccountTransportConflict::Generation {
            selector: *selector,
            generation: *generation,
        },
        TransportAdoptionConflict::ResponderEndpoint {
            selector,
            generation,
            endpoint_id,
            owner,
        } => SameAccountTransportConflict::ResponderEndpoint {
            selector: *selector,
            generation: *generation,
            endpoint_id: *endpoint_id,
            owner: *owner,
        },
    }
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
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    TransportBinding(#[from] TransportBindingStoreError),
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
