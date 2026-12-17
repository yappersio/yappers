//! P-ACCOUNT-LOG AL6: account checkpoints, account-core rotation and the pruning they allow.
//!
//! At runtime start a device declares itself (`DEVICE_FEATURES`: its label and, re-declared at
//! most daily, the evidence of when it last ran; `own_devices`). One maintenance pass then runs
//! at runtime start and after each account sync:
//! 1. B2: this device's newest profile edit that lost to a concurrent rotation is written again
//!    on top of the current profile, once.
//! 2. Rotation (D4): when enough superseded account events lie above the applied rotating
//!    checkpoint, the device writes the next account-core generation: its checkpoint, then the
//!    original signed operations still current (B1), in the same write as the checkpoint's
//!    source append. Devices rotate at thresholds staggered by their place in the manifest, so
//!    siblings seldom rotate at once; the fold judges a merged pair of containers alike on every
//!    device, and the next rotation supersedes it.
//! 3. Older generations are detached as far as no single revocation could leave the device
//!    without a valid checkpoint over them (`rotation_retention`): under its own checkpoint two
//!    below the applied one, under a sibling's only below the newest earlier rotation by another
//!    device. Their operations are carried first: what the applied checkpoint does not cover
//!    into its container, what the fallback checkpoint does not cover into the fallback's.
//! 4. Own source rows the applied checkpoint supersedes at or below the fallback's covered head
//!    (D5) become pruned links.
//!
//! Every write is one transaction, so a crash at any step leaves the next pass to finish it. A
//! pass at an unchanged evidence revision after an idle one returns at once; each new checkpoint
//! reads the own source log once more, page by page, to prune what it newly supersedes.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::PoisonError,
};

use hub_core::{
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountOperationBody, AccountOperationPayload, DeviceFeatures,
        OperationCausalParents,
    },
    governance::{
        DocumentIdBody, DomainOperationPayload, OperationIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id,
    },
    ids::{DocumentId, ManifestId, OperationId},
    limits::{ACCOUNT_CHECKPOINT_COVERED_HEADS, CORE_GENERATION_WINDOW},
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::{
    DocumentStoreError, LocalIdentity, SourceHead, SourceSelector, SourceStoreError, StoreError,
};
use hub_viewbase::{
    AppliedAccountCheckpoint, CompleteGovernanceError, DocumentCatalog, DocumentCatalogError,
    SourceReduction, SourceSelectorKey,
    checkpoint::{
        RetirementAdoption, RotationDiagnostic, RotationRetention,
        prepare_rotating_account_checkpoint, retirement_adoptions, rotating_current_set,
        rotation_backlog, rotation_retention, rotation_trails,
    },
    domain::DecodedDomainBody,
    profile::ProfileRejectionReason,
    validate_complete_governance,
};

use crate::{
    AccountCoreRecoveryError, HubApp, ProfileAuthoringError, ProfileWrite, RebuildAccountViewError,
    account_view_publication::{AccountViewPublicationError, PreparedAccountViewPublication},
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
        SignedOpDocument,
    },
};

const MAX_SOURCE_HEAD_RETRIES: usize = 4;
/// Rows one pruning transaction reads: the source log's page bound.
const PRUNE_BATCH_ROWS: usize = 1_024;

/// When a device rotates the account core (D4). The first device of the manifest rotates at the
/// base thresholds, the next at twice them, and so on; the core-size valve, measured as the
/// growth of the written container since it opened (`core_growth`), grows by a step per place.
/// A device that trails a sibling's rotations (`rotation_trails`, D9) rotates at any backlog,
/// so no device keeps more than about three account-core generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RotationPolicy {
    pub(crate) superseded_operations: u64,
    pub(crate) superseded_bytes: u64,
    pub(crate) core_bytes: u64,
    pub(crate) core_bytes_step: u64,
    /// Whether a trailing device rotates at any backlog (D9 cadence).
    pub(crate) trails: bool,
}

impl RotationPolicy {
    pub(crate) const PRODUCTION: Self = Self {
        superseded_operations: 256,
        superseded_bytes: 1024 * 1024,
        core_bytes: 8 * 1024 * 1024,
        core_bytes_step: 512 * 1024,
        trails: true,
    };

    fn due(
        self,
        rank: u64,
        trailing: bool,
        superseded: u64,
        superseded_bytes: u64,
        core_bytes: u64,
    ) -> bool {
        let factor = rank.saturating_add(1);
        superseded > 0
            && ((self.trails && trailing)
                || superseded >= self.superseded_operations.saturating_mul(factor)
                || superseded_bytes >= self.superseded_bytes.saturating_mul(factor)
                || core_bytes
                    >= self
                        .core_bytes
                        .saturating_add(self.core_bytes_step.saturating_mul(rank)))
    }
}

/// A stable maintenance diagnostic the host can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountCheckpointDiagnostic {
    /// Rule G (AP-5): the next account-core generation lies beyond the device's anchor window, so
    /// this device stops applying newer checkpoints until it is paired again.
    CoreGenerationWindowExceeded,
    /// Forward compatibility: a checkpoint carries a critical extension field this build does not
    /// know, so this device stops rotating until it is updated.
    CheckpointUnknownToThisBuild,
}

impl AccountCheckpointDiagnostic {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::CoreGenerationWindowExceeded => "account_core_generation_window_exceeded",
            Self::CheckpointUnknownToThisBuild => "account_checkpoint_unknown_to_this_build",
        }
    }
}

/// What one [`AccountCheckpointUseCases::maintain`] pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountCheckpointReport {
    /// This device's profile edit written again after it lost to a rotation.
    pub reapplied: Option<OperationId>,
    /// The rotating checkpoint that opened a new account-core generation.
    pub rotated: Option<OperationId>,
    /// Operations carried into the applied account core before an older one was detached.
    pub carried: u64,
    /// Local source rows replaced with their pruned links.
    pub pruned_rows: u64,
    /// Account-core documents detached.
    pub detached_documents: u64,
    /// Rule G (AP-5): why a due rotation could not open a generation.
    pub diagnostic: Option<AccountCheckpointDiagnostic>,
}

/// One authoring attempt against one prepared view.
enum Step {
    Idle,
    Wrote(OperationId),
    /// The local source head moved: prepare the view again and retry.
    Conflict,
    /// H22: a revoked writer's current records were re-signed; prepare the view again and retry,
    /// so the same pass rotates and retires the writer.
    Adopted,
    /// Rule G (AP-5): the next generation is beyond the anchor window.
    WindowExceeded,
    /// A checkpoint this build cannot read blocks rotation until this build is updated.
    UnknownToThisBuild,
}

pub struct AccountCheckpointUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> AccountCheckpointUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    pub(crate) fn publish_sibling_wake_state(
        &self,
        device: &DeviceKeyBundle,
        state: &hub_core::sibling_wake::SiblingWakeState,
        at: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            let latest = prepared
                .base
                .domain()
                .decoded
                .iter()
                .filter(|op| {
                    let body = &op.operation().unsigned.id_body;
                    body.author_device_id == selector.device_id
                        && body.author_device_generation == selector.device_generation
                        && matches!(op.body(), DecodedDomainBody::SiblingWakeState(_))
                })
                .max_by_key(|op| op.operation().unsigned.id_body.source_seq);
            if latest.is_some_and(
                |op| matches!(op.body(), DecodedDomainBody::SiblingWakeState(old) if old == state),
            ) {
                return Ok(Step::Idle);
            }
            self.publish_own(
                identity,
                selector,
                device,
                prepared,
                AccountOperationKind::SIBLING_WAKE_STATE,
                encode_canonical_body(state)?,
                at,
            )
        })
    }

    /// Publishes the account's read-receipt choice; the latest signed record wins on every
    /// device of the account, whichever device wrote it.
    pub fn publish_read_receipts(
        &self,
        device: &DeviceKeyBundle,
        enabled: bool,
        at: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            let choices =
                crate::read_receipts::read_receipt_choices(&prepared.base.domain().decoded);
            let (held, revision) = hub_core::read_receipts::choose(&choices);
            if held.as_ref().is_some_and(|held| held.enabled == enabled) {
                return Ok(Step::Idle);
            }
            let replaced =
                hub_core::read_receipts::replaced_by_next(&choices, held.as_ref(), revision, at);
            self.publish_own(
                identity,
                selector,
                device,
                prepared,
                AccountOperationKind::READ_RECEIPTS,
                encode_canonical_body(&hub_core::read_receipts::ReadReceipts {
                    version: hub_core::wire::WireVersion::new(),
                    enabled,
                    ext: hub_core::read_receipts::ReadReceiptsExt {
                        revision: Some(revision),
                        // `replaced_by_next` names at most MAX_SUPERSEDES.
                        supersedes: (!replaced.is_empty())
                            .then(|| hub_core::bounded::BoundedVec::new(replaced).ok())
                            .flatten(),
                        ..Default::default()
                    },
                })?,
                at,
            )
        })
    }

    /// "My sounds": signs `library` as this device's latest library record, unless the
    /// account's newest record and this device's own last one both hold it already.
    pub(crate) fn publish_personal_sounds(
        &self,
        device: &DeviceKeyBundle,
        library: &hub_core::personal_sounds::PersonalSoundLibrary,
        at: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            let decoded = &prepared.base.domain().decoded;
            let newest = crate::personal_sounds::latest_personal_library(decoded);
            let own =
                crate::personal_sounds::latest_personal_library(decoded.iter().filter(|op| {
                    let body = &op.operation().unsigned.id_body;
                    body.author_device_id == selector.device_id
                        && body.author_device_generation == selector.device_generation
                }));
            if newest.as_ref() == Some(library) && own.as_ref() == Some(library) {
                return Ok(Step::Idle);
            }
            self.publish_own(
                identity,
                selector,
                device,
                prepared,
                AccountOperationKind::PERSONAL_SOUNDS,
                encode_canonical_body(library)?,
                at,
            )
        })
    }

    /// F4: signs `holds`, the DM call rings this device refuses, as its latest ring-holds
    /// record, unless its latest one says the same.
    pub(crate) fn publish_ring_holds(
        &self,
        device: &DeviceKeyBundle,
        holds: &hub_core::ring_holds::RingHolds,
        at: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            let latest = prepared
                .base
                .domain()
                .decoded
                .iter()
                .filter(|op| {
                    let body = &op.operation().unsigned.id_body;
                    body.author_device_id == selector.device_id
                        && body.author_device_generation == selector.device_generation
                        && matches!(op.body(), DecodedDomainBody::RingHolds(_))
                })
                .max_by_key(|op| op.operation().unsigned.id_body.source_seq);
            if latest.is_some_and(
                |op| matches!(op.body(), DecodedDomainBody::RingHolds(old) if old == holds),
            ) {
                return Ok(Step::Idle);
            }
            self.publish_own(
                identity,
                selector,
                device,
                prepared,
                AccountOperationKind::RING_HOLDS,
                encode_canonical_body(holds)?,
                at,
            )
        })
    }

    /// Publish up to 128 changed durable positions; return whether another bounded chunk remains.
    /// Old positions survive interest updates and account-core rotation while the account
    /// keeps the Space; none is published for a Space it left, deleted or was removed from.
    pub(crate) fn publish_sibling_wake_reads(
        &self,
        device: &DeviceKeyBundle,
        at: u64,
    ) -> Result<bool, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        let mut more = false;
        self.retry(&mut prepared, |prepared| {
            let observed = crate::sibling_wake::observed_reads(&prepared.base.domain().decoded);
            let directory = prepared.base.space_directory();
            let mut changed: Vec<_> = self
                .app
                .store()
                .room_scoped_read_markers(identity.account_id())?
                .into_iter()
                // A departed Space's markers stay local; rotation already dropped its receipts.
                .filter(|(room, channel, p)| {
                    !directory.is_departed(*room)
                        && observed
                            .get(&(*room, *channel))
                            .is_none_or(|seen| *seen < (p.created_at_ms, p.operation_id))
                })
                .take(hub_core::sibling_wake::MAX_WAKE_READS + 1)
                .map(|(room, channel, p)| hub_core::sibling_wake::WakeRead {
                    room,
                    channel,
                    created_at_ms: p.created_at_ms,
                    operation: p.operation_id,
                })
                .collect();
            more = changed.len() > hub_core::sibling_wake::MAX_WAKE_READS;
            changed.truncate(hub_core::sibling_wake::MAX_WAKE_READS);
            if changed.is_empty() {
                return Ok(Step::Idle);
            }
            let update = hub_core::sibling_wake::SiblingWakeReads {
                version: WireVersion::new(),
                reads: hub_core::bounded::BoundedVec::new(changed)?,
                ext: Default::default(),
            };
            self.publish_own(
                identity,
                selector,
                device,
                prepared,
                AccountOperationKind::SIBLING_WAKE_READS,
                encode_canonical_body(&update)?,
                at,
            )
        })?;
        Ok(more)
    }

    /// Declares this device, signed by `device`, unless its newest declaration already holds
    /// its label and is less than a day old. Runs at runtime start.
    pub fn declare_device(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        self.declare(device, created_at_ms, false)
    }

    /// [`Self::declare_device`]; with `refresh_only`, only a device that declared before
    /// declares again.
    fn declare(
        &self,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        refresh_only: bool,
    ) -> Result<Option<OperationId>, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let selector = local_selector(identity);
        let mut prepared = self
            .app
            .prepare_rebuilt_account_view(identity.account_id())?;
        self.retry(&mut prepared, |prepared| {
            if refresh_only
                && !prepared
                    .base
                    .device_features()
                    .contains_key(&(selector.device_id, selector.device_generation))
            {
                return Ok(Step::Idle);
            }
            self.publish_declaration(identity, selector, device, created_at_ms, prepared)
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
        self.declare_daily(device, created_at_ms);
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
        let mut prepared = self.app.prepare_rebuilt_account_view(account_id)?;
        self.app
            .observe_own_device_declarations(account_id, prepared.base.device_features());
        report.reapplied = self.reapply_lost_profile(selector, device, created_at_ms, &prepared)?;
        if report.reapplied.is_some() {
            prepared = self.app.prepare_rebuilt_account_view(account_id)?;
        }
        // A rotation that cannot be written (F5: a carried set past the document limit) must not
        // hold back the detach and prune below, which bound the store without it.
        let mut diagnostic = None;
        report.rotated = match self.retry(&mut prepared, |prepared| {
            let step = self.rotate_if_due(selector, device, created_at_ms, policy, prepared)?;
            if matches!(step, Step::WindowExceeded) {
                diagnostic = Some(AccountCheckpointDiagnostic::CoreGenerationWindowExceeded);
            } else if matches!(step, Step::UnknownToThisBuild) {
                diagnostic = Some(AccountCheckpointDiagnostic::CheckpointUnknownToThisBuild);
            }
            Ok(step)
        }) {
            Ok(rotated) => rotated,
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "account core rotation failed; maintenance continues"
                );
                None
            }
        };
        report.diagnostic = diagnostic;
        if let Some(applied) = prepared.applied_checkpoint.clone() {
            let actor = DocumentActor::new(device.device_id(), device.generation())?;
            let retention = rotation_retention(
                &applied,
                &prepared.sources,
                &DocumentCatalog::new(account_id, &account_descriptors(&prepared))?,
                (selector.device_id, selector.device_generation),
            );
            let (carried, detached_cores) =
                self.detach_old_cores(identity, &prepared, &applied, &retention, actor)?;
            report.carried = carried;
            report.pruned_rows = self.prune_local_rows(selector, &applied, &retention)?;
            report.detached_documents = detached_cores;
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

    /// #34: once a day per process, declares this device again when its declaration is a day
    /// old or its label changed; a failure waits for the next day's check.
    fn declare_daily(&self, device: &DeviceKeyBundle, created_at_ms: u64) {
        {
            let mut checked = self
                .app
                .own_devices
                .declaration_checked_at
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if checked.is_some_and(|at| {
                created_at_ms.saturating_sub(at) < crate::own_devices::DECLARATION_REFRESH_MS
            }) {
                return;
            }
            *checked = Some(created_at_ms);
        }
        if let Err(error) = self.declare(device, created_at_ms, true) {
            tracing::debug!(?error, "device declaration was not refreshed");
        }
    }

    /// The durable local identity, which `device` must be. Every account-log publication reads
    /// it first, so a serving-only app (multi-account Seeder) is refused here.
    fn local_identity(
        &self,
        device: &DeviceKeyBundle,
    ) -> Result<LocalIdentity, AccountCheckpointError> {
        if self.app.serving_only() {
            return Err(AccountCheckpointError::ServingOnly);
        }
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
                Step::Idle | Step::WindowExceeded | Step::UnknownToThisBuild => return Ok(None),
                Step::Wrote(operation_id) => {
                    *prepared = self.app.prepare_rebuilt_account_view(account_id)?;
                    return Ok(Some(operation_id));
                }
                Step::Conflict | Step::Adopted => {
                    *prepared = self.app.prepare_rebuilt_account_view(account_id)?;
                }
            }
        }
        Err(AccountCheckpointError::ConcurrentSourceUpdates)
    }

    /// Declares this device: its label, and at most daily the evidence that it ran.
    fn publish_declaration(
        &self,
        identity: LocalIdentity,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        created_at_ms: u64,
        prepared: &PreparedAccountViewPublication,
    ) -> Result<Step, AccountCheckpointError> {
        let own = (selector.device_id, selector.device_generation);
        self.app.observe_own_device_declarations(
            identity.account_id(),
            prepared.base.device_features(),
        );
        let current = prepared.base.device_features().get(&own);
        // A chosen override or the machine's current default label comes first; a previously
        // signed automatic name must not pin an old host name after the OS changes.
        let label = self.app.local_device_label().or_else(|| {
            if self.app.local_device_label_edited() {
                None
            } else {
                current.and_then(|declared| declared.label.clone())
            }
        });
        self.app
            .adopt_declared_local_device_label(label.clone());
        // #34: the declaration is this device's label and its daily "last ran" evidence for its
        // siblings (`own_devices`).
        if current.is_some_and(|declared| {
            declared.label == label
                && created_at_ms.saturating_sub(declared.created_at_ms)
                    < crate::own_devices::DECLARATION_REFRESH_MS
        }) || rank_in_manifest(prepared, own).is_none()
        {
            return Ok(Step::Idle);
        }
        let declaration = DeviceFeatures {
            version: WireVersion::new(),
            features: current.map_or(0, |declared| declared.features),
            ext: hub_core::domain::DeviceFeaturesExt {
                label,
                ..Default::default()
            },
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
        let local = &operation;
        match self.app.local_documents().publish_at_governance_frontier(
            local,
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
        if prepared.applied_checkpoint.is_none() {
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
        let unknown_to_this_build = prepared
            .rotation_diagnostics
            .iter()
            .filter(|diagnostic| {
                matches!(diagnostic, RotationDiagnostic::UnknownToThisBuild { .. })
            })
            .count();
        if unknown_to_this_build > 0 {
            tracing::warn!(
                code = AccountCheckpointDiagnostic::CheckpointUnknownToThisBuild.code(),
                count = unknown_to_this_build,
                "account core rotation is blocked by a checkpoint this build cannot read; update this build"
            );
            return Ok(Step::UnknownToThisBuild);
        }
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
            &prepared.revoked,
        );
        let catalog = DocumentCatalog::new(account_id, &account_descriptors(prepared))?;
        let (superseded, superseded_bytes) =
            rotation_backlog(applied, &prepared.sources, &current, &catalog);
        let core_bytes = core_growth(prepared, applied, &catalog)?;
        let trailing = applied.is_some_and(|applied| {
            rotation_trails(
                applied,
                &prepared.sources,
                &catalog,
                (selector.device_id, selector.device_generation),
            )
        });
        if !policy.due(rank, trailing, superseded, superseded_bytes, core_bytes) {
            return Ok(Step::Idle);
        }
        let governance = validate_complete_governance(account_id, prepared.evidence.governance())?;
        if let Err(waiting) = prepared.base.core_rotation_readiness(&governance) {
            tracing::debug!(?waiting, "account core rotation waits for its gate");
            return Ok(Step::Idle);
        }
        // L11: a RETIRE is folded into the retired set before any checkpoint may cover it, so
        // the set keeps the retired incarnations whatever the checkpoint later prunes.
        if let Some(peer) = unfolded_retirement(self.app, account_id, &prepared.sources) {
            tracing::debug!(
                ?peer,
                "account core rotation waits for a retirement to fold"
            );
            return Ok(Step::Idle);
        }
        let expected_head = self.app.store().local_sources().head(selector)?;
        if own_head(&prepared.sources, selector) != expected_head {
            return Ok(Step::Conflict);
        }
        // H22: a revoked writer's still-current records are re-signed first; the retried step
        // then rotates and retires the writer.
        let adoptions = retirement_adoptions(
            &prepared.sources,
            heads,
            applied.map(AppliedAccountCheckpoint::operation_id),
            &prepared.revoked,
        );
        if !adoptions.is_empty() {
            return self.adopt_revoked_records(
                selector,
                device,
                prepared,
                expected_head,
                &adoptions,
            );
        }
        let Some((checkpoint, head_ids)) = prepare_rotating_account_checkpoint(
            applied,
            &prepared.sources,
            heads,
            &prepared.revoked,
        ) else {
            tracing::warn!(
                selectors = prepared.sources.len(),
                limit = ACCOUNT_CHECKPOINT_COVERED_HEADS,
                "account core rotation has no checkpoint to write: no head, too many selectors, \
                 or a result that would not cover the applied checkpoint"
            );
            return Ok(Step::Idle);
        };
        // Rule G (AP-5): open the smallest generation above max(anchor, applied) that no held
        // account core occupies, never beyond the anchor window.
        let anchor = prepared.evidence.anchor_generation();
        let held: BTreeSet<u32> = prepared
            .evidence
            .documents()
            .iter()
            .filter_map(|document| document.descriptor.account.as_ref())
            .filter(|body| body.document_kind == DocumentKind::ACCOUNT_CORE && body.partition == 0)
            .map(|body| body.generation)
            .collect();
        let Some(generation) = next_core_generation(
            anchor,
            applied.map(AppliedAccountCheckpoint::core_generation),
            &held,
        ) else {
            tracing::warn!(
                anchor,
                window = CORE_GENERATION_WINDOW,
                "account core rotation is beyond the anchor window; pair this device again"
            );
            return Ok(Step::WindowExceeded);
        };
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
        let mut operations = Vec::with_capacity(current.len() + head_ids.len() + 1);
        operations.push(operation.clone());
        let mut carried_ids = BTreeSet::new();
        for operation_id in &current {
            let carried = accepted
                .get(operation_id)
                .ok_or(AccountCheckpointError::CurrentOperationMissing)?;
            carried_ids.insert(*operation_id);
            operations.push((*carried).clone());
        }
        // Rule H (AP-5): every covered head is carried, also a superseded one. A head the sources
        // no longer accept was frozen out, so its original comes from the applied container.
        let applied_operations = prepared.applied_container_operations()?;
        for operation_id in head_ids {
            if !carried_ids.insert(operation_id) {
                continue;
            }
            let head = accepted
                .get(&operation_id)
                .copied()
                .or_else(|| {
                    applied_operations
                        .iter()
                        .find(|operation| operation.unsigned.operation_id == operation_id)
                })
                .ok_or(AccountCheckpointError::CoveredHeadMissing)?;
            operations.push(head.clone());
        }
        let mut container = SignedOpDocument::create_with_operations(
            descriptor.clone(),
            DocumentActor::new(device.device_id(), device.generation())?,
            DocumentLimits::production(),
            &operations,
            catalog.clone(),
        )?;
        let local = &operation;
        match self.app.local_documents().publish_rotation(
            local,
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

    /// H22: re-signs each adoption under this device, one after another on its own source chain,
    /// into the account core it writes to. The copies decide state exactly like the revoked
    /// writer's originals, which then leave the current set.
    fn adopt_revoked_records(
        &self,
        selector: SourceSelector,
        device: &DeviceKeyBundle,
        prepared: &PreparedAccountViewPublication,
        mut expected_head: Option<SourceHead>,
        adoptions: &[RetirementAdoption],
    ) -> Result<Step, AccountCheckpointError> {
        let identity = self.local_identity(device)?;
        let target = prepared.core_authoring_target()?;
        self.app
            .recover_local_account_core_target(identity, &target)?;
        let manifest = &prepared.base.snapshot().id_body.manifest;
        let mut written = 0_usize;
        for adoption in adoptions {
            // A relisting Joined copy names the Left copy signed just before it.
            let Some(payload) = adoption.payload_after(expected_head.map(|head| head.operation_id))
            else {
                break;
            };
            let operation = build_operation_with_payload(
                device,
                manifest.manifest_id,
                target.descriptor(),
                expected_head,
                payload,
                adoption.created_at_ms,
            )?;
            match self.app.local_documents().publish_at_governance_frontier(
                &operation,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                target.descriptor().clone(),
                DocumentActor::new(selector.device_id, selector.device_generation)?,
                DocumentLimits::production(),
            ) {
                Ok(_) => {}
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => {
                    return Ok(Step::Conflict);
                }
                Err(error) => return Err(AccountCheckpointError::Publication(Box::new(error))),
            }
            expected_head = Some(SourceHead {
                source_seq: operation.unsigned.id_body.source_seq,
                operation_id: operation.unsigned.operation_id,
            });
            written += 1;
        }
        if written == 0 {
            return Ok(Step::Idle);
        }
        tracing::info!(
            records = written,
            "account core rotation re-signed a revoked device's current records before retiring it"
        );
        Ok(Step::Adopted)
    }

    /// Detaches every account-core generation the retention rule lets go (F1). Each one first
    /// receives the own operations a failed document write left only in the source log; then
    /// its held operations are carried: those the applied checkpoint does not cover into the
    /// applied container, so a sibling that has not synced them yet still receives them, and
    /// those above the fallback checkpoint's covered heads into the fallback's container, so a
    /// revocation that freezes the applied checkpoint out still finds every chain complete.
    fn detach_old_cores(
        &self,
        identity: LocalIdentity,
        prepared: &PreparedAccountViewPublication,
        applied: &AppliedAccountCheckpoint,
        retention: &RotationRetention,
        actor: DocumentActor,
    ) -> Result<(u64, u64), AccountCheckpointError> {
        if retention.detach_below <= 1 {
            return Ok((0, 0));
        }
        let account_id = applied.account_id();
        let target = prepared.core_authoring_target()?;
        let fallback = retention
            .fallback
            .as_ref()
            .filter(|fallback| fallback.core_generation >= 2)
            .map(|fallback| {
                AccountDocumentDescriptor::account_core_generation(
                    account_id,
                    fallback.core_generation,
                )
                .map(|descriptor| (descriptor, &fallback.checkpoint))
            })
            .transpose()?;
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
        let holds = |document_id: DocumentId| {
            prepared
                .evidence
                .documents()
                .iter()
                .any(|document| document.document_id == document_id)
        };
        let documents = self.app.store().documents();
        let mut carried = 0_u64;
        let mut detached = 0_u64;
        // Carried descriptors remain available after detach, but only held
        // documents may be recovered and detached in this pass.
        for body in prepared
            .evidence
            .documents()
            .iter()
            .filter_map(|document| document.descriptor.account.clone())
        {
            if body.document_kind != DocumentKind::ACCOUNT_CORE
                || body.generation == 0
                || body.generation >= retention.detach_below
            {
                continue;
            }
            let descriptor = AccountDocumentDescriptor::new(account_id, body)?;
            self.app
                .recover_local_account_core_generation(identity, &descriptor)?;
            let Some(snapshot) = documents.get(account_id, descriptor.document_id)? else {
                continue;
            };
            let (extracted, _) = SignedOpDocument::extract_saved(
                descriptor.clone(),
                &snapshot.bytes,
                DocumentLimits::production(),
            )?;
            let mut to_target = Vec::new();
            let mut to_fallback = Vec::new();
            for operation in extracted.operations {
                if !held.contains(&operation.unsigned.operation_id) {
                    continue;
                }
                if !covers(applied.checkpoint(), &operation) {
                    to_target.push(operation);
                } else if fallback
                    .as_ref()
                    .is_some_and(|(_, checkpoint)| !covers(checkpoint, &operation))
                {
                    to_fallback.push(operation);
                }
            }
            let mut carries = vec![(target.descriptor().clone(), to_target)];
            if let Some((container, _)) = &fallback {
                carries.push((container.clone(), to_fallback));
            }
            let mut complete = true;
            for (container, operations) in carries {
                if operations.is_empty() {
                    continue;
                }
                if !holds(container.document_id) {
                    // Merging would create a container without its checkpoint.
                    complete = false;
                    break;
                }
                let merge = self.app.local_documents().merge_carried_operations(
                    container,
                    actor.clone(),
                    DocumentLimits::production(),
                    &operations,
                    prepared.document_catalog.clone(),
                )?;
                carried = carried.saturating_add(merge.inserted as u64);
                if merge.refused > 0 {
                    complete = false;
                    break;
                }
            }
            if !complete {
                // Keep the old generation until every operation it holds has a place.
                tracing::warn!("account core detach postponed: operations could not be carried");
                continue;
            }
            let owner = self
                .app
                .document_owners
                .owner(account_id, descriptor.document_id)
                .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
            let _guard = owner
                .lock()
                .map_err(|_| PublicationError::DocumentOwnerUnavailable)?;
            match documents.detach(account_id, descriptor.document_id, snapshot.revision) {
                Ok(_) => detached = detached.saturating_add(1),
                // Sync changed it since it was read; the next pass carries again.
                Err(DocumentStoreError::DocumentRevisionConflict { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok((carried, detached))
    }

    /// Replaces this device's covered rows with their pruned links, batch by batch: the
    /// operations the applied rotating checkpoint supersedes at or below the fallback
    /// checkpoint's covered head (D5, F1). Each
    /// checkpoint's pass judges every row again (F3), so a row an earlier pass kept as current
    /// is pruned once a later checkpoint supersedes it.
    fn prune_local_rows(
        &self,
        selector: SourceSelector,
        applied: &AppliedAccountCheckpoint,
        retention: &RotationRetention,
    ) -> Result<u64, AccountCheckpointError> {
        let Some(ceiling) = retention
            .fallback
            .as_ref()
            .map(|fallback| &fallback.checkpoint)
            .and_then(|checkpoint| {
                checkpoint.covered_head(selector.device_id, selector.device_generation)
            })
            .map(|head| head.source_seq)
        else {
            return Ok(0);
        };
        let mut pruned = 0_u64;
        loop {
            let progress = self.app.store().local_sources().prune_covered_rows(
                selector,
                applied.operation_id(),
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
}

/// L11 checkpoint rule: a peer whose RETIREs among `sources` name an incarnation this device's
/// retired set has not folded yet, when one does. A checkpoint base never covers an unfolded
/// RETIRE; a store that cannot answer counts as unfolded, so the rotation waits.
pub(crate) fn unfolded_retirement(
    app: &HubApp,
    account_id: hub_core::ids::AccountId,
    sources: &[SourceReduction],
) -> Option<hub_core::ids::AccountId> {
    let accepted: Vec<_> = sources.iter().flat_map(SourceReduction::accepted).collect();
    hub_viewbase::group_private_policies_by_peer(account_id, &accepted)
        .into_iter()
        .find_map(|(peer, policies)| {
            let named = hub_viewbase::retired_incarnations(account_id, peer, &policies);
            if named.is_empty() {
                return None;
            }
            let folded = app
                .store()
                .relationships()
                .retired_incarnations(account_id, peer);
            (!folded.is_ok_and(|folded| named.is_subset(&folded))).then_some(peer)
        })
}

fn local_selector(identity: LocalIdentity) -> SourceSelector {
    SourceSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    }
}

/// Rule G (AP-5): the smallest account-core generation above `max(anchor, applied or 1)` that no
/// held container occupies, or `None` when the next free generation lies beyond the anchor
/// window (or the space is exhausted). Gaps stay legal.
fn next_core_generation(anchor: u32, applied: Option<u32>, held: &BTreeSet<u32>) -> Option<u32> {
    let mut generation = anchor.max(applied.unwrap_or(1));
    loop {
        generation = generation.checked_add(1)?;
        if !held.contains(&generation) {
            break;
        }
    }
    (generation <= anchor.saturating_add(CORE_GENERATION_WINDOW)).then_some(generation)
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
    prepared.document_catalog.descriptors().cloned().collect()
}

/// How far the account core this device writes to grew since it opened (the D4 size valve):
/// generation one by its document size, a rotated container by the canonical bytes of the
/// account-core operations above its checkpoint's covered heads. What the container carried at
/// its opening does not count, so a large current set alone never makes every pass rotate.
fn core_growth(
    prepared: &PreparedAccountViewPublication,
    applied: Option<&AppliedAccountCheckpoint>,
    catalog: &DocumentCatalog,
) -> Result<u64, AccountCheckpointError> {
    let Some(applied) = applied else {
        let target = prepared.core_authoring_target()?;
        return Ok(prepared
            .evidence
            .documents()
            .iter()
            .find(|document| document.document_id == target.descriptor().document_id)
            .map_or(0, |document| document.bytes.len() as u64));
    };
    let mut bytes = 0_u64;
    for operation in prepared
        .sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(|accepted| accepted.operation())
    {
        let body = &operation.unsigned.id_body;
        if catalog
            .descriptor(body.document_id)
            .is_none_or(|descriptor| descriptor.document_kind != DocumentKind::ACCOUNT_CORE)
            || applied
                .checkpoint()
                .covered_head(body.author_device_id, body.author_device_generation)
                .is_some_and(|head| body.source_seq <= head.source_seq)
        {
            continue;
        }
        bytes = bytes.saturating_add(
            encode_canonical_body(operation).map_or(0, |encoded| encoded.len() as u64),
        );
    }
    Ok(bytes)
}

/// Whether `checkpoint` covers `operation`: it lies at or below its selector's covered head.
fn covers(checkpoint: &AccountCheckpoint, operation: &SignedOp) -> bool {
    let body = &operation.unsigned.id_body;
    checkpoint
        .covered_head(body.author_device_id, body.author_device_generation)
        .is_some_and(|head| body.source_seq <= head.source_seq)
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
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: kind,
        causal_parents: OperationCausalParents::new(Vec::new())?,
        operation_body: AccountOperationBody::new(body)?,
    };
    build_operation_with_payload(
        device,
        manifest_id,
        descriptor,
        expected_head,
        encode_canonical_body(&payload)?,
        created_at_ms,
    )
}

/// [`build_operation`] for account-operation payload bytes this build may not be able to encode
/// itself, such as a checkpoint carrying a critical field it does not know.
fn build_operation_with_payload(
    device: &DeviceKeyBundle,
    manifest_id: ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    payload: Vec<u8>,
    created_at_ms: u64,
) -> Result<SignedOp, AccountCheckpointError> {
    let source_seq = expected_head
        .map_or(Some(1), |head| head.source_seq.checked_add(1))
        .ok_or(AccountCheckpointError::SourceSequenceExhausted)?;
    let id_body = OperationIdBody {
        ext: Default::default(),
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
        payload: DomainOperationPayload::new(payload)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body)?,
        id_body,
    })?)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountCheckpointError {
    /// Multi-account Seeder: this app serves only and authors no account-log record.
    #[error("this account is not in use here and authors nothing")]
    ServingOnly,
    #[error(transparent)]
    ReadMarkers(#[from] hub_store::RoomScopedReadMarkerError),
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("unlocked local device does not match the durable identity")]
    LocalDeviceMismatch,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("a current operation of the rotation is not held")]
    CurrentOperationMissing,
    #[error("a covered head operation of the rotation is not held")]
    CoveredHeadMissing,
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
    Evidence(#[from] AccountViewPublicationError),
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
