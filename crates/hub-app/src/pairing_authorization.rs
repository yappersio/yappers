use std::{fmt, time::Duration};

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, GovernanceOpId, PairingSessionId},
    limits::ACTIVE_DEVICES,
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
    operation: GovernanceEnvelope,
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

    pub(crate) fn operation(&self) -> &GovernanceEnvelope {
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

impl PreparedPairingAuthorizationCeremony {
    /// Closes the account's governance with a checkpoint when one is due, before the new
    /// device's authorization is signed: written over exactly the captured frontier (the store's
    /// CAS keeps "the person compared this frontier" true), so the authorization's parents become
    /// the checkpoint's heads. `true` when one was written; a failure is logged and the pairing
    /// continues without one.
    pub(crate) fn checkpoint_if_due(
        &mut self,
        root: &hub_crypto::RootSigningKey,
        approver: &hub_crypto::DeviceKeyBundle,
        store: &Store,
    ) -> bool {
        let written = crate::governance_checkpoint_writer::write_checkpoint_if_due(
            root,
            approver,
            store,
            &self.snapshot,
        );
        match written {
            Ok(true) => {}
            Ok(false) => return false,
            Err(error) => {
                tracing::info!(%error, "pairing: no governance checkpoint was written");
                return false;
            }
        }
        match load_current_governance(store, self.proposal.proposal().requested_account_id) {
            Ok(snapshot) => {
                self.snapshot = snapshot;
                true
            }
            Err(error) => {
                // The checkpoint is durable; the authorization's frontier CAS then fails and the
                // approval is retried over the new heads.
                tracing::warn!(%error, "pairing: governance reload after the checkpoint failed");
                true
            }
        }
    }
}

/// Loads durable governance before root unlock, requires the authority the comparison captured,
/// and checks the wire manifest capacity. Its commit is conditional on that same frontier.
pub(crate) fn prepare_pairing_authorization(
    proposal: &VerifiedPairingAuthorizationProposal,
    store: &Store,
    expected: &crate::pairing_comparison::CapturedPairingAuthority,
) -> Result<PreparedPairingAuthorizationCeremony, PairingRootAuthorizationError> {
    let mut snapshot = load_current_governance(store, proposal.proposal().requested_account_id)?;
    if let Some(authority) = expected.captured() {
        let manifest = snapshot.complete().authority_snapshot()?;
        if snapshot.frontier.as_slice() != authority.governance_heads()
            || manifest.manifest().manifest_id != authority.manifest_id()
        {
            return Err(PairingRootAuthorizationError::AuthorityChanged);
        }
        // Exactly what the person compared, so a change after this read fails the commit CAS.
        snapshot.frontier = authority.governance_heads().to_vec();
    }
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
    Ok(
        authorize_prepared_pairing_device_with_outcome(vault, prepared, store, |_| None)?
            .0
            .authorization,
    )
}

pub(crate) struct PairingDeviceAuthorizationOutcome {
    pub(crate) authorization: QuarantinedDeviceAuthorization,
    pub(crate) changed: bool,
}

/// Consumes `vault` to sign one authorization and hands the still-unlocked session back, so
/// the same approval call can withdraw a pending device under the root it already unlocked.
pub(crate) fn authorize_prepared_pairing_device_with_outcome(
    vault: RootVaultSession,
    prepared: PreparedPairingAuthorizationCeremony,
    store: &Store,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<hub_core::wire::Ed25519PublicKey>,
) -> Result<(PairingDeviceAuthorizationOutcome, RootVaultSession), PairingRootAuthorizationError> {
    authorize_prepared_with_ttl(vault, prepared, store, ROOT_AUTHORIZATION_SESSION_TTL, pins)
}

fn authorize_prepared_with_ttl(
    vault: RootVaultSession,
    prepared: PreparedPairingAuthorizationCeremony,
    store: &Store,
    ttl: Duration,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<hub_core::wire::Ed25519PublicKey>,
) -> Result<(PairingDeviceAuthorizationOutcome, RootVaultSession), PairingRootAuthorizationError> {
    let root = RootLockGuard::new(vault);
    let prepare = || {
        let account_id = root.root().account_id();
        if account_id != prepared.proposal.proposal().requested_account_id {
            return Err(PairingRootAuthorizationError::WrongRootAccount);
        }
        if root.unlocked_elapsed() >= ttl {
            return Err(PairingRootAuthorizationError::Expired);
        }
        let plan = plan_authorization(root.root(), &prepared.proposal, &prepared.snapshot)?;
        let output = match &plan {
            AuthorizationPlan::Existing(output) | AuthorizationPlan::Append(output) => output,
        };
        let state = match store.mailbox().current_sync_state(account_id) {
            Ok(state) => state,
            Err(_) => {
                tracing::warn!(
                    "pairing mailbox control is unavailable; device enrollment remains pending"
                );
                None
            }
        };
        let pending = !output
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == prepared.proposal.proposal().initiator_device_id
                    && device.device_generation
                        == prepared.proposal.proposal().proposed_device_generation
            });
        // The account's own installed authority says which devices are revoked; without it
        // nothing is judged revoked and nothing is dropped.
        let authority = match store
            .mailbox()
            .load_control_authority(account_id, account_id)
        {
            Ok(authority) => authority,
            Err(_) => {
                tracing::warn!("pairing: own mailbox authority unreadable; nothing is pruned");
                None
            }
        };
        let credentials = crate::mailbox::pairing::root::approve(
            root.root(),
            &prepared.proposal,
            output.operation(),
            pending,
            state,
            |store| root.0.mailbox_root(store),
            &pins,
            |device, generation| {
                authority
                    .as_ref()
                    .is_some_and(|authority| authority.known_revoked(device, generation))
            },
        )?;
        if root.unlocked_elapsed() >= ttl {
            return Err(PairingRootAuthorizationError::Expired);
        }
        Ok((plan, credentials))
    };
    // Real-network swarm: the account's own mailbox control (its first store enrollment, just
    // after creation) may commit between this read and the pairing's commit; the commit then
    // refuses (`StateChanged`, or `Conflict` for an equal revision). Read the control again
    // and sign the credentials anew, while the root is still held, a bounded few times.
    let mut attempt = 0;
    let (plan, credentials) = loop {
        attempt += 1;
        let (plan, credentials) = prepare()?;
        match commit_authorization(store, &prepared, &pins, &plan, &credentials) {
            Err(PairingRootAuthorizationError::Mailbox(error))
                if attempt < PAIRING_COMMIT_ATTEMPTS
                    && matches!(
                        error.as_ref(),
                        hub_store::mailbox::MailboxError::StateChanged
                            | hub_store::mailbox::MailboxError::Conflict
                    ) => {}
            committed => {
                committed?;
                break (plan, credentials);
            }
        }
    };
    let vault = root.into_session();

    let (output, changed) = match plan {
        AuthorizationPlan::Existing(output) => (output, false),
        AuthorizationPlan::Append(output) => (output, true),
    };
    if !credentials.skipped.is_empty() {
        tracing::warn!(
            pending_stores = credentials.skipped.len(),
            "pairing completed with pending store enrollment"
        );
    }
    Ok((
        PairingDeviceAuthorizationOutcome {
            authorization: output,
            changed,
        },
        vault,
    ))
}

/// The bounded attempts [`authorize_prepared_with_ttl`] makes at its commit when the account's
/// own mailbox control moved meanwhile.
const PAIRING_COMMIT_ATTEMPTS: u32 = 3;

// Test hook: the next commits on this thread refuse as an equal-revision mailbox control
// conflict would, before anything is written.
#[cfg(test)]
thread_local! {
    static REFUSE_NEXT_COMMITS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Test hook: makes the next `count` pairing commits on this thread refuse with a mailbox
/// control conflict.
#[cfg(test)]
pub(crate) fn refuse_next_commits_for_test(count: u32) {
    REFUSE_NEXT_COMMITS.with(|refusals| refusals.set(count));
}

/// Commits the signed authorization `plan` with its mailbox `credentials`, conditional on the
/// governance frontier `prepared` read and on the current mailbox control. A refusal writes
/// nothing.
fn commit_authorization(
    store: &Store,
    prepared: &PreparedPairingAuthorizationCeremony,
    pins: &impl Fn(hub_core::mailbox::ids::StoreId) -> Option<hub_core::wire::Ed25519PublicKey>,
    plan: &AuthorizationPlan,
    credentials: &crate::mailbox::pairing::root::RootPairingCredentials,
) -> Result<(), PairingRootAuthorizationError> {
    #[cfg(test)]
    if REFUSE_NEXT_COMMITS.with(|refusals| {
        let left = refusals.get();
        refusals.set(left.saturating_sub(1));
        left > 0
    }) {
        return Err(mailbox_error(hub_store::mailbox::MailboxError::Conflict));
    }
    let (output, changed) = match plan {
        AuthorizationPlan::Existing(output) => (output, false),
        AuthorizationPlan::Append(output) => (output, true),
    };
    let manifest = validated_manifest(output, output.governance().operations())?;
    let incoming = hub_viewbase::ValidatedMailboxAuthority::validate(
        output.manifest().id_body.account_id,
        output.governance().operations().to_vec(),
    )
    .map_err(hub_store::mailbox::MailboxError::from)
    .map_err(mailbox_error)?;
    let authority = store
        .mailbox()
        .prepare_control_authority(output.manifest().id_body.account_id, incoming.clone())
        .map_err(mailbox_error)?;
    let mailbox = credentials
        .state
        .clone()
        .map(|state| {
            store
                .mailbox()
                .prepare_control_image(state.account, state, pins)
        })
        .transpose();
    let mailbox = match mailbox {
        Ok(image) => image,
        Err(
            hub_store::mailbox::MailboxError::PendingAuthority
            | hub_store::mailbox::MailboxError::Unsupported(_)
            | hub_store::mailbox::MailboxError::Canonical(
                hub_core::codec::CanonicalWireError::Unknown(_),
            ),
        ) => {
            // No configured authority means no roster publication, not a failed
            // ordinary pairing. The exact existing owner image remains untouched.
            tracing::warn!("pairing mailbox image unavailable; store enrollment remains pending");
            None
        }
        Err(error) => return Err(mailbox_error(error)),
    };
    let kind = if changed {
        hub_store::mailbox::control::PairingCommitKind::Append
    } else {
        hub_store::mailbox::control::PairingCommitKind::Existing
    };
    store
        .commit_pairing_authority(hub_store::mailbox::control::PairingAuthorityCommitInput {
            operation: output.operation(),
            expected_frontier: &prepared.snapshot.frontier,
            manifest: &manifest,
            kind,
            authority,
            mailbox,
            certificate: credentials.certificate.clone(),
        })
        .map(|_| ())
        .map_err(|error| match error {
            hub_store::mailbox::control::PairingAuthorityCommitError::Governance(error) => {
                PairingRootAuthorizationError::Commit(error)
            }
            hub_store::mailbox::control::PairingAuthorityCommitError::Mailbox(error) => {
                mailbox_error(error)
            }
            hub_store::mailbox::control::PairingAuthorityCommitError::Binding => {
                PairingRootAuthorizationError::AuthorizationRejected
            }
        })
}

fn mailbox_error(error: hub_store::mailbox::MailboxError) -> PairingRootAuthorizationError {
    PairingRootAuthorizationError::Mailbox(Box::new(error))
}

fn validated_manifest(
    output: &QuarantinedDeviceAuthorization,
    operations: &[GovernanceEnvelope],
) -> Result<ValidatedManifest, PairingRootAuthorizationError> {
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(output.manifest(), operations)?;
    catalog
        .validated_manifest(output.manifest.manifest_id)
        .ok_or(PairingRootAuthorizationError::AuthorizationRejected)
}

struct RootLockGuard(RootVaultSession);

impl RootLockGuard {
    fn new(vault: RootVaultSession) -> Self {
        Self(vault)
    }

    fn root(&self) -> &RootSigningKey {
        self.0.root()
    }

    fn unlocked_elapsed(&self) -> Duration {
        self.0.unlocked_elapsed()
    }

    fn into_session(self) -> RootVaultSession {
        self.0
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
    operations: Vec<GovernanceEnvelope>,
    complete: CompleteGovernance,
}

impl GovernanceSnapshot {
    pub(crate) fn frontier(&self) -> &[GovernanceOpId] {
        &self.frontier
    }

    pub(crate) fn operations(&self) -> &[GovernanceEnvelope] {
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
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: proposal.initiator_device_id,
        device_generation: proposal.proposed_device_generation,
        signing_public_key: proposal.signing_public_key,
        encryption_public_key: proposal.encryption_public_key,
        iroh_endpoint_id: proposal.stable_device_proof.unsigned.iroh_endpoint_id,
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
    let operation =
        root.authorize_pending_device_payload(payload.clone(), parents, logical_height)?;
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
    if !updated.reduction().devices.iter().any(|device| {
        device.device_id == payload.device_id
            && device.generations.last().is_some_and(|generation| {
                generation.pending && generation.selected_authorization_id == Some(operation_id)
            })
    }) {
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
    current_operations: &[GovernanceEnvelope],
) -> Result<Option<GovernanceEnvelope>, PairingRootAuthorizationError> {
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
    if !(generation.active || generation.pending)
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
    current_operations: &[GovernanceEnvelope],
) -> Result<Option<GovernanceEnvelope>, PairingRootAuthorizationError> {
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
    if !(generation.active || generation.pending)
        || generation.conflicting_authorizations
        || !generation.conflict_resolved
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

/// Whether this account already consumed `offer`'s pairing code: its exact device generation
/// was authorized, whether the joiner completed it, it is still pending, or an abandoned
/// approval rolled it back. A pairing code is single-use, so any later use is refused.
pub(crate) fn offer_was_approved(
    store: &Store,
    account_id: AccountId,
    offer: &hub_core::pairing::PairingSessionOffer,
) -> Result<bool, PairingRootAuthorizationError> {
    let governance = load_current_governance(store, account_id)?;
    Ok(governance
        .complete()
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
        .and_then(|generation| generation.authorization.as_ref())
        .is_some_and(|payload| {
            payload.signing_public_key == offer.signing_public_key
                && payload.encryption_public_key == offer.encryption_public_key
                && payload.iroh_endpoint_id == offer.initiator_endpoint_id
        }))
}

fn output(
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
    operation: GovernanceEnvelope,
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

    if reduction
        .devices
        .iter()
        .filter_map(|device| device.generations.last())
        .filter(|generation| generation.active || generation.pending)
        .filter_map(|generation| generation.authorization.as_ref())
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

/// Reserve technical manifest capacity for pending pairings too. This is the
/// unchanged 32-entry wire bound, not a five-device product policy.
fn require_device_place(
    reduction: &GovernanceReduction,
    proposal: &hub_core::pairing::PairingAuthorizationProposal,
) -> Result<(), PairingRootAuthorizationError> {
    reduction
        .manifest
        .as_ref()
        .map_err(|_| PairingRootAuthorizationError::InvalidCurrentGovernance)?;
    let current = reduction
        .devices
        .iter()
        .filter_map(|device| {
            device
                .generations
                .last()
                .map(|generation| (device.device_id, generation))
        })
        .filter(|(_, generation)| generation.active || generation.pending)
        .collect::<Vec<_>>();
    let already_authorized = current.iter().any(|(id, generation)| {
        *id == proposal.initiator_device_id
            && generation.device_generation == proposal.proposed_device_generation
    });
    if !already_authorized && current.len() >= ACTIVE_DEVICES {
        return Err(PairingRootAuthorizationError::DeviceLimitReached {
            active: current.len(),
            limit: ACTIVE_DEVICES,
        });
    }
    Ok(())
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
    /// Current mailbox sources or closed credential effects refused this root ceremony.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    #[error("root authorization ceremony expired")]
    Expired,
    #[error("unlocked root belongs to a different account")]
    WrongRootAccount,
    #[error("current governance has no mailbox")]
    MissingMailbox,
    #[error("current durable governance is incomplete or inconsistent")]
    InvalidCurrentGovernance,
    #[error("the account authority changed after the words were shown")]
    AuthorityChanged,
    #[error("proposed device generation conflicts with current governance")]
    DeviceGenerationConflict,
    #[error("proposed device reuses an active key or EndpointId")]
    ActiveIdentityReuse,
    #[error("device manifest capacity is full ({active}/{limit})")]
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
