//! P-ACCOUNT-LOG AL5-lite and AL6: account checkpoints, account-core rotation and the pruning
//! they allow.
//!
//! At runtime start a device declares account-core rotation support once (`DEVICE_FEATURES`,
//! bit 0); rotation waits until every active device of the manifest has declared it. One
//! maintenance pass then runs at runtime start and after each account sync:
//! 1. AL5-lite: while no rotation applies, a device whose view holds retired activity that no
//!    applied checkpoint covers writes a generation-one checkpoint.
//! 2. B2: this device's newest profile edit that lost to a concurrent rotation is written again
//!    on top of the current profile, once.
//! 3. Rotation (D4): when enough superseded account events lie above the applied rotating
//!    checkpoint, the device writes the next account-core generation: its checkpoint, then the
//!    original signed operations still current (B1), in the same write as the checkpoint's
//!    source append. Devices rotate at thresholds staggered by their place in the manifest, so
//!    siblings seldom rotate at once; the fold judges a merged pair of containers alike on every
//!    device, and the next rotation supersedes it.
//! 4. A generation two below the applied one is detached, after the operations its checkpoint
//!    does not cover are carried into the applied container.
//! 5. Own source rows behind the second-newest checkpoint (D5) become pruned links, and activity
//!    documents whose operations are all covered are detached.
//!
//! Every write is one transaction, so a crash at any step leaves the next pass to finish it. The
//! work is bounded by the current state and the events since the last checkpoint, never by the
//! account's age: a pass at an unchanged evidence revision after an idle one returns at once.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountOperationBody, AccountOperationPayload,
        DEVICE_FEATURE_CORE_ROTATION_V1, DeviceFeatures, OperationCausalParents,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{AccountId, ManifestId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::{
    DocumentStoreError, LocalIdentity, SourceHead, SourceSelector, SourceStoreError, StoreError,
};
use hub_viewbase::{
    AppliedAccountCheckpoint, CompleteGovernanceError, DocumentCatalog, DocumentCatalogError,
    SourceReduction, SourceSelectorKey,
    checkpoint::{prepare_rotating_account_checkpoint, rotating_current_set, rotation_backlog},
    domain::DecodedDomainBody,
    prepare_account_checkpoint,
    profile::ProfileRejectionReason,
    uncovered_activity_operations, validate_complete_governance,
};

use crate::{
    AccountCoreRecoveryError, HubApp, ProfileAuthoringError, ProfileWrite, RebuildAccountViewError,
    account_view_publication::PreparedAccountViewPublication,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
        SignedOpDocument,
    },
};

const MAX_SOURCE_HEAD_RETRIES: usize = 4;
/// Rows one pruning transaction reads: the source log's page bound.
const PRUNE_BATCH_ROWS: usize = 1_024;

/// When a device rotates the account core (D4). The first device of the manifest rotates at the
/// base thresholds, the next at twice them, and so on; the core-size valve grows by a step per
/// place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RotationPolicy {
    pub(crate) superseded_operations: u64,
    pub(crate) superseded_bytes: u64,
    pub(crate) core_bytes: u64,
    pub(crate) core_bytes_step: u64,
}

impl RotationPolicy {
    pub(crate) const PRODUCTION: Self = Self {
        superseded_operations: 256,
        superseded_bytes: 1024 * 1024,
        core_bytes: 8 * 1024 * 1024,
        core_bytes_step: 512 * 1024,
    };

    fn due(self, rank: u64, superseded: u64, superseded_bytes: u64, core_bytes: u64) -> bool {
        let factor = rank.saturating_add(1);
        superseded > 0
            && (superseded >= self.superseded_operations.saturating_mul(factor)
                || superseded_bytes >= self.superseded_bytes.saturating_mul(factor)
                || core_bytes
                    >= self
                        .core_bytes
                        .saturating_add(self.core_bytes_step.saturating_mul(rank)))
    }
}

/// What one [`AccountCheckpointUseCases::maintain`] pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountCheckpointReport {
    /// The generation-one (AL5-lite) checkpoint this pass wrote, if one was due.
    pub written: Option<OperationId>,
    /// This device's profile edit written again after it lost to a rotation.
    pub reapplied: Option<OperationId>,
    /// The rotating checkpoint that opened a new account-core generation.
    pub rotated: Option<OperationId>,
    /// Operations carried into the applied account core before an older one was detached.
    pub carried: u64,
    /// Local source rows replaced with their pruned links.
    pub pruned_rows: u64,
    /// Activity and account-core documents detached.
    pub detached_documents: u64,
}

/// One authoring attempt against one prepared view.
enum Step {
    Idle,
    Wrote(OperationId),
    /// The local source head moved: prepare the view again and retry.
    Conflict,
}

pub struct AccountCheckpointUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> AccountCheckpointUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// Declares, signed by `device`, that this device supports account-core rotation, unless
    /// its newest declaration already does. Runs at runtime start.
    pub fn declare_support(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            self.declare_rotation_support(identity, selector, device, created_at_ms, prepared)
        })
    }

    /// Runs one maintenance pass for the local account, signed by `device`.
    pub fn maintain(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
    ) -> Result<AccountCheckpointReport, AccountCheckpointError> {
        self.maintain_with(device, created_at_ms, RotationPolicy::PRODUCTION)
    }

    pub(crate) fn maintain_with(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        policy: RotationPolicy,
    ) -> Result<AccountCheckpointReport, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let account_id = identity.account_id();
        let revision = self
            .app
            .store()
            .account_views()
            .evidence_revision(account_id)?;
        if self
            .app
            .account_maintenance_idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account_id)
            == Some(&revision)
        {
            return Ok(AccountCheckpointReport::default());
        }
        let selector = local_selector(identity);
        let mut report = AccountCheckpointReport::default();
        let activity = self
            .app
            .store()
            .documents()
            .activity_descriptors(account_id)?;
        let mut prepared = self.app.prepare_rebuilt_account_view(account_id)?;
        if !activity.is_empty() {
            report.written = self.retry(&mut prepared, |prepared| {
                self.write_activity_checkpoint(identity, selector, device, created_at_ms, prepared)
            })?;
        }
        report.reapplied = self.reapply_lost_profile(selector, device, created_at_ms, &prepared)?;
        if report.reapplied.is_some() {
            prepared = self.app.prepare_rebuilt_account_view(account_id)?;
        }
        report.rotated = self.retry(&mut prepared, |prepared| {
            self.rotate_if_due(selector, device, created_at_ms, policy, prepared)
        })?;
        if let Some(applied) = prepared.applied_checkpoint.clone() {
            let actor = DocumentActor::new(device.device_id(), device.generation())?;
            let (carried, detached_cores) = self.detach_old_cores(&prepared, &applied, actor)?;
            report.carried = carried;
            report.pruned_rows = self.prune_local_rows(selector, &prepared, &applied)?;
            report.detached_documents = detached_cores
                .saturating_add(self.detach_activity_documents(account_id, &applied, activity)?);
        }
        if report == AccountCheckpointReport::default() {
            self.app
                .account_maintenance_idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(account_id, revision);
        }
        Ok(report)
    }

    /// The durable local identity, which `device` must be.
    fn local_identity(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<LocalIdentity, AccountCheckpointError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(AccountCheckpointError::AccountNotInitialized)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(AccountCheckpointError::LocalDeviceMismatch);
        }
        Ok(identity)
    }

    /// Runs `step` against `prepared`, preparing the view again after a write or a moved source
    /// head, a bounded number of times.
    fn retry(
        &self,
        prepared: &mut PreparedAccountViewPublication,
        mut step: impl FnMut(&PreparedAccountViewPublication) -> Result<Step, AccountCheckpointError>,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let account_id = prepared.evidence.account_id();
        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            match step(prepared)? {
                Step::Idle => return Ok(None),
                Step::Wrote(operation_id) => {
                    *prepared = self.app.prepare_rebuilt_account_view(account_id)?;
                    return Ok(Some(operation_id));
                }
                Step::Conflict => {
                    *prepared = self.app.prepare_rebuilt_account_view(account_id)?;
                }
            }
        }
        Err(AccountCheckpointError::ConcurrentSourceUpdates)
    }

    /// AL5-lite: a generation-one checkpoint when the view holds activity no applied checkpoint
    /// covers. Under a rotation the next rotation covers activity instead.
    fn write_activity_checkpoint(
        &self,
        identity: LocalIdentity,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        prepared: &PreparedAccountViewPublication,
    ) -> Result<Step, AccountCheckpointError> {
        let applied = prepared.applied_checkpoint.as_ref();
        if applied.is_some_and(|applied| applied.core_generation() >= 2)
            || uncovered_activity_operations(&prepared.sources) == 0
        {
            return Ok(Step::Idle);
        }
        let Some(checkpoint) = prepare_account_checkpoint(applied, &prepared.sources) else {
            return Ok(Step::Idle);
        };
        self.publish_own(
            identity,
            selector,
            device,
            prepared,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            encode_canonical_body(&checkpoint)?,
            created_at_ms,
        )
    }

    /// Declares this device's account-core rotation support, once.
    fn declare_rotation_support(
        &self,
        identity: LocalIdentity,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        prepared: &PreparedAccountViewPublication,
    ) -> Result<Step, AccountCheckpointError> {
        let own = (selector.device_id, selector.device_generation);
        if prepared
            .base
            .device_features()
            .get(&own)
            .is_some_and(|declared| declared.features & DEVICE_FEATURE_CORE_ROTATION_V1 != 0)
            || rank_in_manifest(prepared, own).is_none()
        {
            return Ok(Step::Idle);
        }
        let declaration = DeviceFeatures {
            version: WireVersion::new(),
            features: DEVICE_FEATURE_CORE_ROTATION_V1,
            ext: Default::default(),
        };
        self.publish_own(
            identity,
            selector,
            device,
            prepared,
            AccountOperationKind::DEVICE_FEATURES,
            encode_canonical_body(&declaration)?,
            created_at_ms,
        )
    }

    /// Signs one operation of `kind` into the account core `prepared` targets and publishes it.
    #[allow(clippy::too_many_arguments)]
    fn publish_own(
        &self,
        identity: LocalIdentity,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        prepared: &PreparedAccountViewPublication,
        kind: AccountOperationKind,
        body: Vec<u8>,
        created_at_ms: u64,
    ) -> Result<Step, AccountCheckpointError> {
        let expected_head = self.app.store().local_sources().head(selector)?;
        if own_head(&prepared.sources, selector) != expected_head {
            return Ok(Step::Conflict);
        }
        let target = prepared.core_authoring_target()?;
        self.app
            .recover_local_account_core_target(identity, &target)?;
        let manifest = &prepared.base.snapshot().id_body.manifest;
        let operation = build_operation(
            device,
            manifest.manifest_id,
            target.descriptor(),
            expected_head,
            kind,
            body,
            created_at_ms,
        )?;
        let local = device.prove_locally_authored(&operation)?;
        match self.app.local_documents().publish_at_governance_frontier(
            &local,
            expected_head,
            manifest.id_body.governance_heads.as_slice(),
            target.descriptor().clone(),
            DocumentActor::new(device.device_id(), device.generation())?,
            DocumentLimits::production(),
        ) {
            Ok(_) => Ok(Step::Wrote(operation.unsigned.operation_id)),
            Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => {
                Ok(Step::Conflict)
            }
            Err(error) => Err(AccountCheckpointError::Publication(Box::new(error))),
        }
    }

    /// B2: this device's newest profile edit the applied rotation rejected as late is written
    /// again, unless a later edit of this device already stands above the barrier.
    fn reapply_lost_profile(
        &self,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        prepared: &PreparedAccountViewPublication,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        if prepared
            .applied_checkpoint
            .as_ref()
            .is_none_or(|applied| applied.core_generation() < 2)
        {
            return Ok(None);
        }
        let profile = prepared.base.profile();
        let late: BTreeSet<_> = profile
            .rejected
            .iter()
            .filter(|rejected| rejected.reason == ProfileRejectionReason::LateAfterRotation)
            .map(|rejected| rejected.operation_id)
            .collect();
        let own = prepared
            .base
            .domain()
            .decoded
            .iter()
            .filter_map(|operation| {
                let unsigned = &operation.operation().unsigned;
                let body = &unsigned.id_body;
                match operation.body() {
                    DecodedDomainBody::ProfileSet(set)
                        if body.author_device_id == selector.device_id
                            && body.author_device_generation == selector.device_generation =>
                    {
                        Some((body.source_seq, unsigned.operation_id, set))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        let Some((lost_seq, _, lost)) = own
            .iter()
            .filter(|(_, operation_id, _)| late.contains(operation_id))
            .max_by_key(|(source_seq, operation_id, _)| (*source_seq, *operation_id))
        else {
            return Ok(None);
        };
        if own.iter().any(|(source_seq, operation_id, _)| {
            source_seq > lost_seq && !late.contains(operation_id)
        }) {
            return Ok(None);
        }
        let outcome = self
            .app
            .profile_authoring()
            .reapply(device, lost, created_at_ms)
            .map_err(|error| AccountCheckpointError::Profile(Box::new(error)))?;
        Ok((outcome.write == ProfileWrite::Inserted).then_some(outcome.operation_id))
    }

    /// D4: writes the next account-core generation when the account's superseded events reach
    /// this device's staggered threshold and every active device supports rotation.
    fn rotate_if_due(
        &self,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        policy: RotationPolicy,
        prepared: &PreparedAccountViewPublication,
    ) -> Result<Step, AccountCheckpointError> {
        let account_id = selector.account_id;
        let Some(rank) =
            rank_in_manifest(prepared, (selector.device_id, selector.device_generation))
        else {
            return Ok(Step::Idle);
        };
        let applied = prepared.applied_checkpoint.as_ref();
        let heads = &prepared.base.profile().heads;
        let current = rotating_current_set(
            &prepared.sources,
            heads,
            applied.map(AppliedAccountCheckpoint::operation_id),
        );
        let catalog = DocumentCatalog::new(account_id, &account_descriptors(prepared))?;
        let (superseded, superseded_bytes) =
            rotation_backlog(applied, &prepared.sources, &current, &catalog);
        let target = prepared.core_authoring_target()?;
        let core_bytes = prepared
            .evidence
            .documents()
            .iter()
            .find(|document| document.document_id == target.descriptor().document_id)
            .map_or(0, |document| document.bytes.len() as u64);
        if !policy.due(rank, superseded, superseded_bytes, core_bytes) {
            return Ok(Step::Idle);
        }
        let governance = validate_complete_governance(account_id, prepared.evidence.governance())?;
        if let Err(waiting) = prepared.base.core_rotation_readiness(&governance) {
            tracing::debug!(?waiting, "account core rotation waits for its gate");
            return Ok(Step::Idle);
        }
        let expected_head = self.app.store().local_sources().head(selector)?;
        if own_head(&prepared.sources, selector) != expected_head {
            return Ok(Step::Conflict);
        }
        let Some(checkpoint) =
            prepare_rotating_account_checkpoint(applied, &prepared.sources, heads)
        else {
            return Ok(Step::Idle);
        };
        let generation = catalog
            .newest_core_generation()
            .checked_add(1)
            .ok_or(AccountCheckpointError::CoreGenerationExhausted)?;
        let descriptor =
            AccountDocumentDescriptor::account_core_generation(account_id, generation)?;
        let manifest = &prepared.base.snapshot().id_body.manifest;
        let operation = build_operation(
            device,
            manifest.manifest_id,
            &descriptor,
            expected_head,
            AccountOperationKind::ACCOUNT_CHECKPOINT,
            encode_canonical_body(&checkpoint)?,
            created_at_ms,
        )?;
        let accepted: BTreeMap<_, _> = prepared
            .sources
            .iter()
            .flat_map(SourceReduction::accepted)
            .map(|accepted| {
                (
                    accepted.operation().unsigned.operation_id,
                    accepted.operation(),
                )
            })
            .collect();
        let mut operations = Vec::with_capacity(current.len() + 1);
        operations.push(operation.clone());
        for operation_id in &current {
            let carried = accepted
                .get(operation_id)
                .ok_or(AccountCheckpointError::CurrentOperationMissing)?;
            operations.push((*carried).clone());
        }
        let mut container = SignedOpDocument::create_with_operations(
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation())?,
            DocumentLimits::production(),
            &operations,
        )?;
        let local = device.prove_locally_authored(&operation)?;
        match self.app.local_documents().publish_rotation(
            &local,
            expected_head,
            manifest.id_body.governance_heads.as_slice(),
            &mut container,
        ) {
            Ok(_) => Ok(Step::Wrote(operation.unsigned.operation_id)),
            Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => {
                Ok(Step::Conflict)
            }
            Err(error)
                if self
                    .app
                    .store()
                    .documents()
                    .get(account_id, descriptor.document_id)?
                    .is_some() =>
            {
                // A sibling's container of this generation arrived first; the next pass judges
                // it, and rotates past it only when it does not apply.
                tracing::debug!(
                    ?error,
                    "account core rotation lost to a sibling's container"
                );
                Ok(Step::Idle)
            }
            Err(error) => Err(AccountCheckpointError::Publication(Box::new(error))),
        }
    }

    /// Detaches every account-core generation two or more below the applied one, after carrying
    /// the operations of it that the applied checkpoint does not cover into the applied
    /// container, so a sibling that has not synced them yet still receives them.
    fn detach_old_cores(
        &self,
        prepared: &PreparedAccountViewPublication,
        applied: &AppliedAccountCheckpoint,
        actor: DocumentActor,
    ) -> Result<(u64, u64), AccountCheckpointError> {
        let Some(newest_detached) = applied.core_generation().checked_sub(2) else {
            return Ok((0, 0));
        };
        let account_id = applied.account_id();
        let target = prepared.core_authoring_target()?;
        let held: BTreeSet<_> = prepared
            .sources
            .iter()
            .flat_map(|source| {
                source
                    .accepted()
                    .iter()
                    .map(|accepted| accepted.operation().unsigned.operation_id)
                    .chain(
                        source
                            .buffered()
                            .iter()
                            .map(|buffered| buffered.operation_id),
                    )
            })
            .collect();
        let mut carried = 0_u64;
        let mut detached = 0_u64;
        for document in prepared.evidence.documents() {
            let Some(body) = document.descriptor.account.clone() else {
                continue;
            };
            if body.document_kind != DocumentKind::ACCOUNT_CORE
                || body.generation == 0
                || body.generation > newest_detached
            {
                continue;
            }
            let descriptor = AccountDocumentDescriptor::new(account_id, body)?;
            let (extracted, _) = SignedOpDocument::extract_saved(
                descriptor,
                &document.bytes,
                DocumentLimits::production(),
            )?;
            let uncovered: Vec<_> = extracted
                .operations
                .into_iter()
                .filter(|operation| {
                    let body = &operation.unsigned.id_body;
                    held.contains(&operation.unsigned.operation_id)
                        && applied
                            .checkpoint()
                            .covered_head(body.author_device_id, body.author_device_generation)
                            .is_none_or(|head| body.source_seq > head.source_seq)
                })
                .collect();
            if !uncovered.is_empty() {
                let merge = self.app.local_documents().merge_carried_operations(
                    target.descriptor().clone(),
                    actor.clone(),
                    DocumentLimits::production(),
                    &uncovered,
                )?;
                if merge.refused > 0 {
                    // The applied container cannot take them; keep the old generation for now.
                    tracing::warn!(
                        refused = merge.refused,
                        "account core detach postponed: operations could not be carried"
                    );
                    continue;
                }
                carried = carried.saturating_add(merge.inserted as u64);
            }
            match self.app.store().documents().detach(
                account_id,
                document.document_id,
                document.revision,
            ) {
                Ok(_) => detached = detached.saturating_add(1),
                // Sync changed it since the view was prepared; the next pass carries again.
                Err(DocumentStoreError::DocumentRevisionConflict { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok((carried, detached))
    }

    /// Replaces this device's covered rows with their pruned links, batch by batch: behind the
    /// applied generation-one checkpoint, or, under a rotation, the operations the second-newest
    /// checkpoint covers that the applied one supersedes (D5), reading only what that checkpoint
    /// covered beyond its own predecessor.
    fn prune_local_rows(
        &self,
        selector: SourceSelector,
        prepared: &PreparedAccountViewPublication,
        applied: &AppliedAccountCheckpoint,
    ) -> Result<u64, AccountCheckpointError> {
        let own_covered = |checkpoint: &AccountCheckpoint| {
            checkpoint
                .covered_head(selector.device_id, selector.device_generation)
                .map(|head| head.source_seq)
        };
        let (floor, ceiling) = if applied.core_generation() >= 2 {
            let Some(previous) = applied
                .checkpoint()
                .previous
                .and_then(|id| checkpoint_body(&prepared.sources, id))
            else {
                return Ok(0);
            };
            let Some(ceiling) = own_covered(&previous) else {
                return Ok(0);
            };
            let floor = previous
                .previous
                .and_then(|id| checkpoint_body(&prepared.sources, id))
                .and_then(|earlier| own_covered(&earlier))
                .unwrap_or(0)
                .min(ceiling);
            (floor, ceiling)
        } else {
            let Some(ceiling) = own_covered(applied.checkpoint()) else {
                return Ok(0);
            };
            (0, ceiling)
        };
        let mut pruned = 0_u64;
        loop {
            let progress = self.app.store().local_sources().prune_covered_rows(
                selector,
                applied.operation_id(),
                floor,
                ceiling,
                PRUNE_BATCH_ROWS,
                |operation| applied.prunes(operation),
            )?;
            pruned = pruned.saturating_add(progress.pruned);
            if progress.complete {
                return Ok(pruned);
            }
        }
    }

    /// Detaches every activity document whose operations the checkpoint all lets prune.
    fn detach_activity_documents(
        &self,
        account_id: AccountId,
        applied: &AppliedAccountCheckpoint,
        activity: Vec<DocumentIdBody>,
    ) -> Result<u64, AccountCheckpointError> {
        let documents = self.app.store().documents();
        let mut detached = 0_u64;
        for body in activity {
            let descriptor = AccountDocumentDescriptor::new(account_id, body)?;
            let document_id = descriptor.document_id;
            let Some(snapshot) = documents.get(account_id, document_id)? else {
                continue;
            };
            let (extracted, _) = SignedOpDocument::extract_saved(
                descriptor,
                &snapshot.bytes,
                DocumentLimits::production(),
            )?;
            if extracted
                .operations
                .iter()
                .all(|operation| applied.prunes(operation))
            {
                documents.detach(account_id, document_id, snapshot.revision)?;
                detached = detached.saturating_add(1);
            }
        }
        Ok(detached)
    }
}

fn local_selector(identity: LocalIdentity) -> SourceSelector {
    SourceSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    }
}

/// The place of `selector` among the manifest's active devices, ordered by device and
/// generation; `None` when it is not active.
fn rank_in_manifest(
    prepared: &PreparedAccountViewPublication,
    selector: SourceSelectorKey,
) -> Option<u64> {
    let mut active: Vec<_> = prepared
        .base
        .snapshot()
        .id_body
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .map(|device| (device.device_id, device.device_generation))
        .collect();
    active.sort_unstable();
    active
        .iter()
        .position(|active| *active == selector)
        .map(|rank| rank as u64)
}

/// The account documents the view was prepared from.
fn account_descriptors(prepared: &PreparedAccountViewPublication) -> Vec<DocumentIdBody> {
    prepared
        .evidence
        .documents()
        .iter()
        .filter_map(|document| document.descriptor.account.clone())
        .collect()
}

/// The body of the accepted account checkpoint `operation_id`, as `sources` hold it.
fn checkpoint_body(
    sources: &[SourceReduction],
    operation_id: OperationId,
) -> Option<AccountCheckpoint> {
    let operation = sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(|accepted| accepted.operation())
        .find(|operation| operation.unsigned.operation_id == operation_id)?;
    let payload = decode_canonical_body::<AccountOperationPayload>(
        operation.unsigned.id_body.payload.as_slice(),
    )
    .ok()?;
    (payload.operation_kind == AccountOperationKind::ACCOUNT_CHECKPOINT)
        .then(|| decode_canonical_body(payload.operation_body.as_slice()).ok())
        .flatten()
}

/// This device's head as its source reduction holds it: its newest accepted operation, or the
/// covered head when that is newer.
fn own_head(sources: &[SourceReduction], selector: SourceSelector) -> Option<SourceHead> {
    let reduction = sources.iter().find(|reduction| {
        reduction.device_id() == selector.device_id
            && reduction.device_generation() == selector.device_generation
    })?;
    let accepted = reduction
        .accepted()
        .iter()
        .map(|accepted| {
            let unsigned = &accepted.operation().unsigned;
            (unsigned.id_body.source_seq, unsigned.operation_id)
        })
        .max();
    let covered = reduction
        .covered()
        .map(|head| (head.source_seq, head.operation_id));
    accepted
        .max(covered)
        .map(|(source_seq, operation_id)| SourceHead {
            source_seq,
            operation_id,
        })
}

fn build_operation(
    device: &DeviceKeyBundle,
    manifest_id: ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    kind: AccountOperationKind,
    body: Vec<u8>,
    created_at_ms: u64,
) -> Result<SignedOp, AccountCheckpointError> {
    let payload = AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: kind,
        causal_parents: OperationCausalParents::new(Vec::new())?,
        operation_body: AccountOperationBody::new(body)?,
    };
    let source_seq = expected_head
        .map_or(Some(1), |head| head.source_seq.checked_add(1))
        .ok_or(AccountCheckpointError::SourceSequenceExhausted)?;
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: expected_head.map(|head| head.operation_id),
        created_at_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload)?)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body)?,
        id_body,
    })?)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCheckpointError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked local device does not match the durable identity")]
    LocalDeviceMismatch,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("account-core generation is exhausted")]
    CoreGenerationExhausted,
    #[error("a current operation of the rotation is not held")]
    CurrentOperationMissing,
    #[error("local source changed too often while writing the account checkpoint")]
    ConcurrentSourceUpdates,
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Documents(#[from] DocumentStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    Catalog(#[from] DocumentCatalogError),
    #[error(transparent)]
    Governance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error("account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
    #[error("re-applying a lost profile edit failed")]
    Profile(#[source] Box<ProfileAuthoringError>),
}

impl From<AccountCoreRecoveryError> for AccountCheckpointError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}

impl From<PublicationError> for AccountCheckpointError {
    fn from(error: PublicationError) -> Self {
        Self::Publication(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
