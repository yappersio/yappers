use std::{fmt, time::Duration};

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, GovernanceRefs, RootGovernanceEnvelope},
    ids::{AccountId, GovernanceOpId, PairingSessionId},
    limits::MAX_ACCOUNT_DEVICES,
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    wire::{PairingTranscriptDigest, WireVersion},
};
use hub_crypto::{
    CryptoError, RootSigningKey, RootVaultSession, VerifiedPairingAuthorizationProposal,
};
use hub_store::{
    GovernanceManifestCommitError, GovernanceStoreError, MAX_GOVERNANCE_OPERATIONS, Store,
};
use hub_viewbase::{
    CompleteGovernance, CompleteGovernanceError, GovernanceReduction, ManifestCatalog,
    ManifestCatalogError, ValidatedManifest, validate_complete_governance,
};

const ROOT_AUTHORIZATION_SESSION_TTL: Duration = Duration::from_secs(60);
const GOVERNANCE_PAGE_RECORDS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuarantinedDeviceAuthorization {
    session_id: PairingSessionId,
    transcript_digest: PairingTranscriptDigest,
    operation: RootGovernanceEnvelope,
    manifest: DeviceManifest,
    governance: GovernanceSnapshot,
    initial_route: Option<DeviceRouteEnvelope>,
}

impl QuarantinedDeviceAuthorization {
    pub(crate) const fn session_id(&self) -> PairingSessionId {
        self.session_id
    }

    pub(crate) const fn transcript_digest(&self) -> PairingTranscriptDigest {
        self.transcript_digest
    }

    pub(crate) fn operation(&self) -> &RootGovernanceEnvelope {
        &self.operation
    }

    pub(crate) fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }

    pub(crate) const fn governance(&self) -> &GovernanceSnapshot {
        &self.governance
    }

    pub(crate) fn initial_route(&self) -> Option<&DeviceRouteEnvelope> {
        self.initial_route.as_ref()
    }
}

pub(crate) struct PreparedPairingAuthorizationCeremony {
    proposal: VerifiedPairingAuthorizationProposal,
    snapshot: GovernanceSnapshot,
}

/// Loads and validates durable governance before the UI unlocks root authority. A device
/// that would pass [`MAX_ACCOUNT_DEVICES`] is refused here, before the root is asked for.
pub(crate) fn prepare_pairing_authorization(
    proposal: &VerifiedPairingAuthorizationProposal,
    store: &Store,
) -> Result<PreparedPairingAuthorizationCeremony, PairingRootAuthorizationError> {
    let snapshot = load_current_governance(store, proposal.proposal().requested_account_id)?;
    require_device_place(snapshot.complete().reduction(), proposal.proposal())?;
    Ok(PreparedPairingAuthorizationCeremony {
        proposal: proposal.clone(),
        snapshot,
    })
}

/// Consumes one freshly unlocked root session and persists at most one
/// frontier-CAS-protected authorization operation. Output remains quarantined.
#[cfg(test)]
pub(crate) fn authorize_prepared_pairing_device(
    vault: RootVaultSession,
    prepared: PreparedPairingAuthorizationCeremony,
    store: &Store,
) -> Result<QuarantinedDeviceAuthorization, PairingRootAuthorizationError> {
    Ok(authorize_prepared_pairing_device_with_outcome(vault, prepared, store)?.authorization)
}

pub(crate) struct PairingDeviceAuthorizationOutcome {
    pub(crate) authorization: QuarantinedDeviceAuthorization,
    pub(crate) changed: bool,
}

pub(crate) fn authorize_prepared_pairing_device_with_outcome(
    vault: RootVaultSession,
    prepared: PreparedPairingAuthorizationCeremony,
    store: &Store,
) -> Result<PairingDeviceAuthorizationOutcome, PairingRootAuthorizationError> {
    authorize_prepared_with_ttl(vault, prepared, store, ROOT_AUTHORIZATION_SESSION_TTL)
}

fn authorize_prepared_with_ttl(
    vault: RootVaultSession,
    prepared: PreparedPairingAuthorizationCeremony,
    store: &Store,
    ttl: Duration,
) -> Result<PairingDeviceAuthorizationOutcome, PairingRootAuthorizationError> {
    let mut root = RootLockGuard::new(vault);
    let result = (|| {
        let account_id = root.root().account_id();
        if account_id != prepared.proposal.proposal().requested_account_id {
            return Err(PairingRootAuthorizationError::WrongRootAccount);
        }
        if root.unlocked_elapsed() >= ttl {
            return Err(PairingRootAuthorizationError::Expired);
        }
        let plan = plan_authorization(root.root(), &prepared.proposal, &prepared.snapshot)?;
        if root.unlocked_elapsed() >= ttl {
            return Err(PairingRootAuthorizationError::Expired);
        }
        Ok(plan)
    })();
    root.lock();
    let plan = result?;

    let (output, changed) = match plan {
        AuthorizationPlan::Existing(output) => {
            let manifest = validated_manifest(&output, output.governance().operations())?;
            store.put_manifest_at_governance_frontier(&prepared.snapshot.frontier, &manifest)?;
            (output, false)
        }
        AuthorizationPlan::Append(output) => {
            let manifest = validated_manifest(&output, output.governance().operations())?;
            store.append_governance_with_manifest(
                output.operation(),
                &prepared.snapshot.frontier,
                &manifest,
            )?;
            (output, true)
        }
    };
    Ok(PairingDeviceAuthorizationOutcome {
        authorization: output,
        changed,
    })
}

fn validated_manifest(
    output: &QuarantinedDeviceAuthorization,
    operations: &[RootGovernanceEnvelope],
) -> Result<ValidatedManifest, PairingRootAuthorizationError> {
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(output.manifest(), operations)?;
    catalog
        .validated_manifest(output.manifest.manifest_id)
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)
}

struct RootLockGuard(Option<RootVaultSession>);

impl RootLockGuard {
    fn new(vault: RootVaultSession) -> Self {
        Self(Some(vault))
    }

    fn root(&self) -> &RootSigningKey {
        self.0
            .as_ref()
            .expect("root lock guard is consumed once")
            .root()
    }

    fn unlocked_elapsed(&self) -> Duration {
        self.0
            .as_ref()
            .expect("root lock guard is consumed once")
            .unlocked_elapsed()
    }

    fn lock(&mut self) {
        if let Some(vault) = self.0.take() {
            vault.lock();
        }
    }
}

impl Drop for RootLockGuard {
    fn drop(&mut self) {
        self.lock();
    }
}

impl fmt::Debug for RootLockGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RootLockGuard([REDACTED])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GovernanceSnapshot {
    frontier: Vec<GovernanceOpId>,
    operations: Vec<RootGovernanceEnvelope>,
    complete: CompleteGovernance,
}

impl GovernanceSnapshot {
    pub(crate) fn frontier(&self) -> &[GovernanceOpId] {
        &self.frontier
    }

    pub(crate) fn operations(&self) -> &[RootGovernanceEnvelope] {
        &self.operations
    }

    pub(crate) const fn complete(&self) -> &CompleteGovernance {
        &self.complete
    }
}

pub(crate) fn load_current_governance(
    store: &Store,
    account_id: AccountId,
) -> Result<GovernanceSnapshot, PairingRootAuthorizationError> {
    let first = store
        .governance()
        .load_page(account_id, None, GOVERNANCE_PAGE_RECORDS)?;
    let frontier = first.frontier.clone();
    let mut operations = first.operations;
    let mut cursor = first.next_operation_id;
    while let Some(after) = cursor {
        let page = store.governance().load_continuation_page(
            account_id,
            after,
            &frontier,
            GOVERNANCE_PAGE_RECORDS,
        )?;
        operations.extend(page.operations);
        if operations.len() > MAX_GOVERNANCE_OPERATIONS {
            return Err(PairingRootAuthorizationError::InvalidCurrentGovernance);
        }
        cursor = page.next_operation_id;
    }
    let complete = validate_complete_governance(account_id, &operations)?;
    if complete.reduction().governance_heads != frontier {
        return Err(PairingRootAuthorizationError::InvalidCurrentGovernance);
    }
    Ok(GovernanceSnapshot {
        frontier,
        operations,
        complete,
    })
}

enum AuthorizationPlan {
    Existing(QuarantinedDeviceAuthorization),
    Append(QuarantinedDeviceAuthorization),
}

fn plan_authorization(
    root: &RootSigningKey,
    verified: &VerifiedPairingAuthorizationProposal,
    snapshot: &GovernanceSnapshot,
) -> Result<AuthorizationPlan, PairingRootAuthorizationError> {
    let proposal = verified.proposal();
    let current_operations = snapshot.operations();
    let reduction = snapshot.complete().reduction();
    let mailbox_inbox_id = reduction
        .mailbox_inbox_id
        .ok_or(PairingRootAuthorizationError::MissingMailbox)?;
    let payload = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: proposal.initiator_device_id,
        device_generation: proposal.proposed_device_generation,
        signing_public_key: proposal.signing_public_key,
        encryption_public_key: proposal.encryption_public_key,
        iroh_endpoint_id: proposal.stable_device_proof.unsigned.iroh_endpoint_id,
        mailbox_inbox_id,
    };

    if let Some(existing) =
        selected_active_device_authorization(reduction, &payload, current_operations)?
    {
        let manifest = snapshot.complete().authority_snapshot()?.manifest().clone();
        return Ok(AuthorizationPlan::Existing(output(
            proposal,
            existing,
            manifest,
            snapshot.clone(),
        )));
    }
    validate_new_device(reduction, proposal)?;
    // Again on the governance the root signs over: a concurrent pairing may have taken the place.
    require_device_place(reduction, proposal)?;

    let parents = GovernanceRefs::new(reduction.governance_heads.clone())
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    let logical_height = next_logical_height(reduction)?;
    let operation = root.authorize_device_payload(payload.clone(), parents, logical_height)?;
    let mut candidate = current_operations.to_vec();
    candidate.push(operation.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let updated = validate_complete_governance(root.account_id(), &candidate)?;
    let operation_id = operation.unsigned.governance_op_id;
    if !updated
        .reduction()
        .accepted
        .iter()
        .any(|node| node.governance_op_id == operation_id)
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let manifest = updated.authority_snapshot()?.manifest().clone();
    if !manifest_has_payload(&manifest, &payload) {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    let frontier = updated.reduction().governance_heads.clone();
    let governance = GovernanceSnapshot {
        frontier,
        operations: candidate,
        complete: updated,
    };
    Ok(AuthorizationPlan::Append(output(
        proposal, operation, manifest, governance,
    )))
}

pub(crate) fn selected_active_device_authorization(
    reduction: &GovernanceReduction,
    payload: &DeviceAuthorizedPayload,
    current_operations: &[RootGovernanceEnvelope],
) -> Result<Option<RootGovernanceEnvelope>, PairingRootAuthorizationError> {
    let Some(generation) = reduction
        .devices
        .iter()
        .find(|device| device.device_id == payload.device_id)
        .and_then(|device| {
            device
                .generations
                .iter()
                .find(|generation| generation.device_generation == payload.device_generation)
        })
    else {
        return Ok(None);
    };
    if !generation.active
        || generation.conflicting_authorizations
        || !generation.conflict_resolved
        || generation.authorization.as_ref() != Some(payload)
    {
        return Err(PairingRootAuthorizationError::DeviceGenerationConflict);
    }
    let operation_id = generation
        .selected_authorization_id
        .ok_or(PairingRootAuthorizationError::DeviceGenerationConflict)?;
    let operation = current_operations
        .iter()
        .find(|operation| operation.unsigned.governance_op_id == operation_id)
        .cloned()
        .ok_or(PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    let selected_payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    if selected_payload != *payload {
        return Err(PairingRootAuthorizationError::InvalidCurrentGovernance);
    }
    Ok(Some(operation))
}

pub(crate) fn selected_authorization_for_proposal(
    reduction: &GovernanceReduction,
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
    current_operations: &[RootGovernanceEnvelope],
) -> Result<Option<RootGovernanceEnvelope>, PairingRootAuthorizationError> {
    let Some(generation) = reduction
        .devices
        .iter()
        .find(|device| device.device_id == proposal.initiator_device_id)
        .and_then(|device| {
            device.generations.iter().find(|generation| {
                generation.device_generation == proposal.proposed_device_generation
            })
        })
    else {
        return Ok(None);
    };
    if !generation.active || generation.conflicting_authorizations || !generation.conflict_resolved
    {
        return Err(PairingRootAuthorizationError::DeviceGenerationConflict);
    }
    let payload = generation
        .authorization
        .as_ref()
        .ok_or(PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    if payload.device_id != proposal.initiator_device_id
        || payload.device_generation != proposal.proposed_device_generation
        || payload.signing_public_key != proposal.signing_public_key
        || payload.encryption_public_key != proposal.encryption_public_key
        || payload.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
    {
        return Err(PairingRootAuthorizationError::AuthorizationRejected);
    }
    selected_active_device_authorization(reduction, payload, current_operations)
}

/// SW-17: an offer whose device the account already holds active, with the same generation,
/// keys and endpoint, is an approval that already happened -- one that crashed after its commit
/// and before the joiner held the device. Returns the current manifest and the selected
/// authorization; any other overlap stays a reuse the transcript check refuses.
pub(crate) fn approved_offer(
    store: &Store,
    account_id: AccountId,
    offer: &hub_core::pairing::PairingSessionOffer,
) -> Result<Option<(hub_core::ids::ManifestId, GovernanceOpId)>, PairingRootAuthorizationError> {
    let governance = load_current_governance(store, account_id)?;
    let complete = governance.complete();
    let Some(generation) = complete
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == offer.initiator_device_id)
        .and_then(|device| {
            device
                .generations
                .iter()
                .find(|generation| generation.device_generation == offer.proposed_device_generation)
        })
    else {
        return Ok(None);
    };
    let (Some(payload), Some(operation_id)) = (
        generation.authorization.as_ref(),
        generation.selected_authorization_id,
    ) else {
        return Ok(None);
    };
    if !generation.active
        || generation.conflicting_authorizations
        || !generation.conflict_resolved
        || payload.signing_public_key != offer.signing_public_key
        || payload.encryption_public_key != offer.encryption_public_key
        || payload.iroh_endpoint_id != offer.initiator_endpoint_id
    {
        return Ok(None);
    }
    let manifest_id = complete.authority_snapshot()?.manifest().manifest_id;
    Ok(Some((manifest_id, operation_id)))
}

fn output(
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
    operation: RootGovernanceEnvelope,
    manifest: DeviceManifest,
    governance: GovernanceSnapshot,
) -> QuarantinedDeviceAuthorization {
    QuarantinedDeviceAuthorization {
        session_id: proposal.session_id,
        transcript_digest: proposal.transcript_digest,
        operation,
        manifest,
        governance,
        initial_route: proposal.initial_route.clone(),
    }
}

fn validate_new_device(
    reduction: &GovernanceReduction,
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
) -> Result<(), PairingRootAuthorizationError> {
    if let Some(device) = reduction
        .devices
        .iter()
        .find(|device| device.device_id == proposal.initiator_device_id)
    {
        let expected = device
            .generations
            .last()
            .and_then(|generation| generation.device_generation.checked_add(1))
            .ok_or(PairingRootAuthorizationError::DeviceGenerationConflict)?;
        let last_is_frozen = device
            .generations
            .last()
            .is_some_and(|generation| !generation.freezes.is_empty());
        if !last_is_frozen || proposal.proposed_device_generation != expected {
            return Err(PairingRootAuthorizationError::DeviceGenerationConflict);
        }
    } else if proposal.proposed_device_generation != 1 {
        return Err(PairingRootAuthorizationError::DeviceGenerationConflict);
    }

    let manifest = reduction
        .manifest
        .as_ref()
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    if manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.signing_public_key == proposal.signing_public_key
                || entry.encryption_public_key == proposal.encryption_public_key
                || entry.iroh_endpoint_id == proposal.stable_device_proof.unsigned.iroh_endpoint_id
        })
    {
        return Err(PairingRootAuthorizationError::ActiveIdentityReuse);
    }
    Ok(())
}

/// P-DEVICE-CAP: refuses a new device once the account's current manifest holds
/// [`MAX_ACCOUNT_DEVICES`] active ones. Frozen and revoked generations do not count; the device
/// already active under the proposal re-runs its own pairing. An account above the cap (restored
/// from the words, or paired before the cap) keeps every device and pairs no more.
fn require_device_place(
    reduction: &GovernanceReduction,
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
) -> Result<(), PairingRootAuthorizationError> {
    let manifest = reduction
        .manifest
        .as_ref()
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    let active = manifest.id_body.active_devices.as_slice();
    let already_active = active.iter().any(|entry| {
        entry.device_id == proposal.initiator_device_id
            && entry.device_generation == proposal.proposed_device_generation
    });
    if !already_active && active.len() >= MAX_ACCOUNT_DEVICES {
        return Err(PairingRootAuthorizationError::DeviceLimitReached {
            active: active.len(),
            limit: MAX_ACCOUNT_DEVICES,
        });
    }
    Ok(())
}

fn manifest_has_payload(manifest: &DeviceManifest, payload: &DeviceAuthorizedPayload) -> bool {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == payload.device_id
                && entry.device_generation == payload.device_generation
                && entry.signing_public_key == payload.signing_public_key
                && entry.encryption_public_key == payload.encryption_public_key
                && entry.iroh_endpoint_id == payload.iroh_endpoint_id
        })
}

fn next_logical_height(
    reduction: &GovernanceReduction,
) -> Result<u64, PairingRootAuthorizationError> {
    if reduction.governance_heads.is_empty() {
        return Ok(0);
    }
    let maximum = reduction
        .governance_heads
        .iter()
        .map(|head| {
            reduction
                .accepted
                .iter()
                .find_map(|node| (node.governance_op_id == *head).then_some(node.logical_height))
                .ok_or(PairingRootAuthorizationError::InvalidCurrentGovernance)
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .ok_or(PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    maximum
        .checked_add(1)
        .ok_or(PairingRootAuthorizationError::LogicalHeightOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRootAuthorizationError {
    #[error("root authorization ceremony expired")]
    Expired,
    #[error("unlocked root belongs to a different account")]
    WrongRootAccount,
    #[error("current governance has no mailbox")]
    MissingMailbox,
    #[error("current durable governance is incomplete or inconsistent")]
    InvalidCurrentGovernance,
    #[error("proposed device generation conflicts with current governance")]
    DeviceGenerationConflict,
    #[error("proposed device reuses an active key or EndpointId")]
    ActiveIdentityReuse,
    #[error("the account already has {active} devices; at most {limit} are allowed")]
    DeviceLimitReached { active: usize, limit: usize },
    #[error("governance logical height overflowed")]
    LogicalHeightOverflow,
    #[error("signed device authorization was not accepted by governance reduction")]
    AuthorizationRejected,
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Store(#[from] GovernanceStoreError),
    #[error(transparent)]
    Commit(#[from] GovernanceManifestCommitError),
    #[error(transparent)]
    Catalog(#[from] ManifestCatalogError),
}

#[cfg(test)]
pub(crate) mod tests;
