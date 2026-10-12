//! Atomic root-free pairing bootstrap installation and catch-up state.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapHash, derive_pairing_bootstrap_hash,
    },
    pairing_recovery::PairingRecoveryDeviceSelector,
};
use hub_crypto::{OpenedPairingBootstrap, OpenedPairingRecoveryBootstrap};
use hub_viewbase::{
    CompleteGovernanceError, ManifestCatalog, ManifestCatalogError, ManifestError,
    ValidatedManifest, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    GovernanceStoreError, ManifestStoreError, Store, StoreError,
    governance::{merge_closure_in_write, snapshot_in_read, snapshot_in_write},
    manifest::{
        apply_prepared_trusted_in_write, prepare_trusted_in_read, trusted_snapshot_in_read,
        trusted_snapshot_in_write,
    },
    schema,
};

mod pending;
mod ready;
pub(crate) mod state;
mod value;

pub use ready::{PairingReadyState, PairingWriterAuthority, PairingWriterManifestOutcome};
pub(crate) use ready::{
    PairingWriterSelector, PreparedWriterManifestTransition,
    apply_checked_writer_manifest_transition_in_write,
    check_prepared_writer_manifest_transition_in_write, enforce_writer_in_write,
    enforce_writer_selector_in_read, enforce_writer_selector_in_write,
    prepare_governance_writer_manifest_transition_in_read,
    prepare_writer_manifest_transition_in_read, target_device,
};
pub(crate) use value::encode_value as encode_bootstrap_value;
use value::{decode_value, encode_value};

pub(super) const MAX_PAIRING_BOOTSTRAPS_TOTAL: usize = 64;
pub(super) const MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum PairingBootstrapStage {
    CatchingUp = 1,
    Ready = 2,
    HistoryUnavailable = 3,
}

impl PairingBootstrapStage {
    fn from_u16(value: u16) -> Result<Self, PairingBootstrapStoreError> {
        match value {
            1 => Ok(Self::CatchingUp),
            2 => Ok(Self::Ready),
            3 => Ok(Self::HistoryUnavailable),
            _ => Err(PairingBootstrapStoreError::Corrupt(
                "pairing bootstrap stage is invalid",
            )),
        }
    }

    #[must_use]
    pub const fn is_catching_up(self) -> bool {
        matches!(self, Self::CatchingUp | Self::HistoryUnavailable)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingBootstrapSnapshot {
    pub stage: PairingBootstrapStage,
    pub ready: Option<PairingReadyState>,
    pub bundle: PairingBootstrapBundle,
}

pub(crate) fn bootstrap_snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<PairingBootstrapSnapshot>, PairingBootstrapStoreError> {
    let table = read
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_value(value.value(), account_id))
        .transpose()
}

pub(crate) fn bootstrap_snapshot_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Option<PairingBootstrapSnapshot>, PairingBootstrapStoreError> {
    let table = write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_value(value.value(), account_id))
        .transpose()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingBootstrapInstallOutcome {
    Installed,
    AlreadyInstalled,
}

pub struct PairingBootstrapRepository<'store> {
    store: &'store Store,
}

impl<'store> PairingBootstrapRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        account_id: AccountId,
    ) -> Result<Option<PairingBootstrapSnapshot>, PairingBootstrapStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::PAIRING_BOOTSTRAPS)
            .map_err(StoreError::from)?;
        table
            .get(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(value.value(), account_id))
            .transpose()
    }

    pub fn mark_history_unavailable(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        account_id: AccountId,
    ) -> Result<(), PairingBootstrapStoreError> {
        self.update_catch_up_stage(
            session_id,
            account_id,
            PairingBootstrapStage::HistoryUnavailable,
        )
    }

    pub fn mark_catching_up(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        account_id: AccountId,
    ) -> Result<(), PairingBootstrapStoreError> {
        self.update_catch_up_stage(session_id, account_id, PairingBootstrapStage::CatchingUp)
    }

    fn update_catch_up_stage(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        account_id: AccountId,
        stage: PairingBootstrapStage,
    ) -> Result<(), PairingBootstrapStoreError> {
        let _identity = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        debug_assert!(stage.is_catching_up());
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let mut snapshot = bootstrap_snapshot_in_read(&read, account_id)?
            .ok_or(PairingBootstrapStoreError::InvalidBootstrap)?;
        crate::identity_init::pairing_attempt::require_active(self.store, session_id)?;
        if snapshot.bundle.session_id != session_id {
            return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
        }
        if snapshot.stage == PairingBootstrapStage::Ready {
            return Ok(());
        }
        if snapshot.stage == stage {
            return Ok(());
        }
        if stage == PairingBootstrapStage::HistoryUnavailable
            && read
                .open_table(schema::PAIRING_CATCH_UP)
                .map_err(StoreError::from)?
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_none()
        {
            return Err(PairingBootstrapStoreError::HistoryEvidenceMissing);
        }
        snapshot.stage = stage;
        let encoded = encode_value(&snapshot)?;
        let prepared = state::prepare_mutation_in_read(&read, account_id, Some(encoded))?;
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_write(&mut write)?;
        let checked = state::check_prepared_in_write(&write, &prepared)?;
        if stage == PairingBootstrapStage::HistoryUnavailable
            && write
                .open_table(schema::PAIRING_CATCH_UP)
                .map_err(StoreError::from)?
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_none()
        {
            return Err(PairingBootstrapStoreError::HistoryEvidenceMissing);
        }
        state::apply_checked_in_write(checked)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn install_opened_for_pending_identity(
        &self,
        opened: &OpenedPairingBootstrap,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        self.install_opened_for_pending_identity_ref(
            OpenedBootstrapRef::initial(opened)?,
            governance,
        )
    }

    pub fn install_opened_recovery_for_pending_identity(
        &self,
        opened: &OpenedPairingRecoveryBootstrap,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        self.install_opened_for_pending_identity_ref(
            OpenedBootstrapRef::recovery(opened)?,
            governance,
        )
    }

    pub async fn install_opened_for_pending_identity_platform_user(
        &self,
        opened: &OpenedPairingBootstrap,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        self.install_opened_for_pending_identity_ref_platform_user(
            OpenedBootstrapRef::initial(opened)?,
            governance,
        )
        .await
    }

    pub async fn install_opened_recovery_for_pending_identity_platform_user(
        &self,
        opened: &OpenedPairingRecoveryBootstrap,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        self.install_opened_for_pending_identity_ref_platform_user(
            OpenedBootstrapRef::recovery(opened)?,
            governance,
        )
        .await
    }

    async fn install_opened_for_pending_identity_ref_platform_user(
        &self,
        opened: OpenedBootstrapRef<'_>,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let bundle = opened.bundle;
        let pending = {
            let _identity_guard = self
                .store
                .account_backup_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.store
                .pending_paired_identity()?
                .ok_or(PairingBootstrapStoreError::PendingIdentityMissing)?
        };
        validate_pending_bundle(&pending, bundle)?;
        let key = crate::VaultKey::new(pending.account_id(), hub_crypto::VaultRecordKind::Device);
        let vault = match self
            .store
            .vault()
            .unlock_exact_device_platform_user(key, pending.device_vault())
            .await
        {
            Ok(Some(vault)) => vault,
            Ok(None) | Err(crate::VaultAccessError::Store(StoreError::VaultNotFound)) => {
                return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
            }
            Err(error) => return Err(error.into()),
        };
        let prepared = PreparedBootstrap::new(&opened, governance)?;
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = self
            .store
            .pending_paired_identity()?
            .ok_or(PairingBootstrapStoreError::PendingIdentityMissing)?;
        crate::identity_init::pairing_attempt::require_bound(self.store, &current)?;
        if !same_pending_identity(&current, &pending) {
            vault.lock();
            return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
        }
        pending::validate(&current, &vault, bundle, &prepared)?;
        vault.lock();
        self.install_prepared(bundle, &prepared)
    }

    fn install_opened_for_pending_identity_ref(
        &self,
        opened: OpenedBootstrapRef<'_>,
        governance: &[GovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let bundle = opened.bundle;
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pending = self
            .store
            .pending_paired_identity()?
            .ok_or(PairingBootstrapStoreError::PendingIdentityMissing)?;
        crate::identity_init::pairing_attempt::require_bound(self.store, &pending)?;
        validate_pending_bundle(&pending, bundle)?;
        let key = crate::VaultKey::new(pending.account_id(), hub_crypto::VaultRecordKind::Device);
        let vault = match self
            .store
            .vault()
            .unlock_exact_device_windows(key, pending.device_vault())
        {
            Ok(Some(vault)) => vault,
            Ok(None) | Err(crate::VaultAccessError::Store(StoreError::VaultNotFound)) => {
                return Err(PairingBootstrapStoreError::PendingIdentityMismatch);
            }
            Err(error) => return Err(error.into()),
        };
        let prepared = PreparedBootstrap::new(&opened, governance)?;
        pending::validate(&pending, &vault, bundle, &prepared)?;
        vault.lock();
        self.install_prepared(bundle, &prepared)
    }

    fn install_prepared(
        &self,
        bundle: &PairingBootstrapBundle,
        prepared: &PreparedBootstrap,
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let account_id = bundle.manifest.id_body.account_id;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared_manifest = prepare_trusted_in_read(&read, &prepared.validated_manifest)?;
        let existing = bootstrap_snapshot_in_read(&read, account_id)?;
        let proposed = match existing.as_ref() {
            Some(existing) if existing.bundle != *bundle => {
                return Err(PairingBootstrapStoreError::InstallConflict);
            }
            Some(existing) => existing.clone(),
            None => PairingBootstrapSnapshot {
                stage: PairingBootstrapStage::CatchingUp,
                ready: None,
                bundle: bundle.clone(),
            },
        };
        let prepared_bootstrap =
            state::prepare_mutation_in_read(&read, account_id, Some(encode_value(&proposed)?))?;
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_write(&mut write)?;

        let checked_bootstrap = state::check_prepared_in_write(&write, &prepared_bootstrap)?;
        if existing.is_some() {
            verify_durable_install(&write, prepared)?;
            state::apply_checked_in_write(checked_bootstrap)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(PairingBootstrapInstallOutcome::AlreadyInstalled);
        }

        merge_closure_in_write(
            &write,
            &prepared.topological_operations,
            bundle.manifest.id_body.governance_heads.as_slice(),
        )?;
        apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        state::apply_checked_in_write(checked_bootstrap)?;
        write.commit().map_err(StoreError::from)?;
        Ok(PairingBootstrapInstallOutcome::Installed)
    }

    pub(crate) fn discard_pending_attempt(
        &self,
        paired: &crate::PairedIdentity,
    ) -> crate::StoreResult<()> {
        self.check_pending_discard(paired)?;
        let account_id = paired.account_id();
        let read = self.store.database().begin_read()?;
        let existing = bootstrap_snapshot_in_read(&read, account_id)
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pending bootstrap"))?;
        if let Some(existing) = &existing {
            if existing.bundle.session_id != paired.transcript().offer.session_id
                || existing.bundle.transcript_digest != paired.transcript_digest()
            {
                return Err(StoreError::IdentityInitConflict);
            }
            validate_pending_bundle(paired, &existing.bundle)
                .map_err(|_| StoreError::IdentityInitConflict)?;
        }
        let prepared = state::prepare_mutation_in_read(&read, account_id, None)
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid bootstrap disposal"))?;
        drop(read);
        let mut write = self.store.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let checked = state::check_prepared_in_write(&write, &prepared)
            .map_err(|_| StoreError::IdentityInitConflict)?;
        crate::pairing_catch_up::discard_pending_in_write(&write, paired)?;
        state::apply_checked_in_write(checked)
            .map_err(|_| StoreError::IdentityInitCorrupt("bootstrap disposal failed"))?;
        write.commit()?;
        Ok(())
    }

    pub(crate) fn check_pending_discard(
        &self,
        paired: &crate::PairedIdentity,
    ) -> crate::StoreResult<()> {
        if let Some(existing) = self
            .get(paired.account_id())
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pending bootstrap"))?
        {
            if existing.bundle.session_id != paired.transcript().offer.session_id
                || existing.bundle.transcript_digest != paired.transcript_digest()
            {
                return Err(StoreError::IdentityInitConflict);
            }
            validate_pending_bundle(paired, &existing.bundle)
                .map_err(|_| StoreError::IdentityInitConflict)?;
        }
        if let Some(evidence) = self
            .store
            .pairing_catch_up()
            .get(paired.account_id())
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pending catch-up"))?
            && (evidence.request.unsigned.requester_device_id != paired.device_id()
                || evidence.request.unsigned.requester_device_generation
                    != paired.device_generation())
        {
            return Err(StoreError::IdentityInitConflict);
        }
        Ok(())
    }
}

fn validate_pending_bundle(
    pending: &crate::PairedIdentity,
    bundle: &PairingBootstrapBundle,
) -> Result<(), PairingBootstrapStoreError> {
    bundle
        .validate_for_recovery(
            pending.transcript(),
            pending.proposal(),
            PairingRecoveryDeviceSelector {
                account_id: bundle.manifest.id_body.account_id,
                device_id: bundle.source_device_id,
                device_generation: bundle.source_device_generation,
            },
            bundle.source_endpoint_id,
        )
        .map_err(|_| PairingBootstrapStoreError::PendingIdentityMismatch)
}

fn same_pending_identity(left: &crate::PairedIdentity, right: &crate::PairedIdentity) -> bool {
    left.matches_authorization(right.transcript(), right.proposal())
        && left.verified_approver_manifest() == right.verified_approver_manifest()
        && matches!(
            (left.device_vault().encode(), right.device_vault().encode()),
            (Ok(left), Ok(right)) if left == right
        )
}

#[derive(Clone, Copy, Debug, Default)]
struct TableUsage {
    rows: usize,
    bytes: usize,
}

fn audit_table<T>(table: &T) -> Result<TableUsage, PairingBootstrapStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let rows = usize::try_from(table.len().map_err(StoreError::from)?)
        .map_err(|_| PairingBootstrapStoreError::InstallQuotaExceeded)?;
    if rows > MAX_PAIRING_BOOTSTRAPS_TOTAL {
        return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
    }
    let mut usage = TableUsage::default();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let account_bytes: [u8; AccountId::BYTE_LEN] = key
            .value()
            .try_into()
            .map_err(|_| PairingBootstrapStoreError::Corrupt("pairing bootstrap key is invalid"))?;
        let account_id = AccountId::from_bytes(account_bytes);
        decode_value(value.value(), account_id)?;
        usage.rows += 1;
        usage.bytes = usage
            .bytes
            .checked_add(value.value().len())
            .filter(|bytes| *bytes <= MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL)
            .ok_or(PairingBootstrapStoreError::InstallQuotaExceeded)?;
    }
    Ok(usage)
}

pub(crate) fn audit_pairing_bootstraps(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    let result = (|| {
        audit_table(&table)?;
        for entry in table.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let account_bytes: [u8; AccountId::BYTE_LEN] =
                key.value().try_into().map_err(|_| {
                    PairingBootstrapStoreError::Corrupt("pairing bootstrap key is invalid")
                })?;
            let account_id = AccountId::from_bytes(account_bytes);
            let bootstrap = decode_value(value.value(), account_id)?;
            let durable = snapshot_in_read(&read, account_id)?;
            let closure = select_exact_ancestor_closure(
                &durable.operations,
                bootstrap
                    .bundle
                    .manifest
                    .id_body
                    .governance_heads
                    .as_slice(),
            )?;
            let opened = OpenedBootstrapRef::durable(&bootstrap.bundle)?;
            let prepared = PreparedBootstrap::from_installed_artifact(&opened, &closure)?;
            verify_durable_install_in_read(&read, &prepared, &durable)?;
            match bootstrap.stage {
                PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable => {}
                PairingBootstrapStage::Ready => {
                    verify_ready_install_in_read(&read, &bootstrap, &durable)?;
                }
            }
        }
        Ok(())
    })();
    result.map_err(|error| match error {
        PairingBootstrapStoreError::Store(error) => error,
        _ => StoreError::Corrupt("pairing bootstrap startup audit failed"),
    })
}

fn select_exact_ancestor_closure(
    governance: &[GovernanceEnvelope],
    target_heads: &[GovernanceOpId],
) -> Result<Vec<GovernanceEnvelope>, PairingBootstrapStoreError> {
    let mut by_id = BTreeMap::new();
    for operation in governance {
        if by_id
            .insert(operation.unsigned.governance_op_id, operation)
            .is_some()
        {
            return Err(PairingBootstrapStoreError::InvalidGovernanceClosure);
        }
    }
    let mut pending = target_heads.to_vec();
    let mut selected = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !selected.insert(operation_id) {
            continue;
        }
        let operation = by_id
            .get(&operation_id)
            .ok_or(PairingBootstrapStoreError::InvalidGovernanceClosure)?;
        pending.extend(
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .copied(),
        );
    }
    selected
        .into_iter()
        .map(|operation_id| {
            by_id
                .get(&operation_id)
                .map(|operation| (*operation).clone())
                .ok_or(PairingBootstrapStoreError::InvalidGovernanceClosure)
        })
        .collect()
}

fn verify_durable_install_in_read(
    read: &redb::ReadTransaction,
    prepared: &PreparedBootstrap,
    current: &crate::governance::GovernanceReadSnapshot,
) -> Result<(), PairingBootstrapStoreError> {
    let durable = current
        .operations
        .iter()
        .cloned()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    if prepared
        .operations_by_id
        .iter()
        .any(|(operation_id, operation)| durable.get(operation_id) != Some(operation))
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap governance is missing or changed",
        ));
    }
    let manifests = trusted_snapshot_in_read(read, prepared.account_id)?;
    if !manifests
        .iter()
        .any(|manifest| manifest == prepared.validated_manifest.manifest())
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap trusted manifest is missing",
        ));
    }
    Ok(())
}

fn verify_ready_install_in_read(
    read: &redb::ReadTransaction,
    bootstrap: &PairingBootstrapSnapshot,
    durable: &crate::governance::GovernanceReadSnapshot,
) -> Result<(), PairingBootstrapStoreError> {
    let account_id = bootstrap.bundle.manifest.id_body.account_id;
    let current = validate_complete_governance(account_id, &durable.operations)?;
    let authority = current.authority_snapshot()?;
    let manifest = authority.manifest();
    if !trusted_snapshot_in_read(read, account_id)?
        .iter()
        .any(|trusted| trusted == manifest)
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing ready current manifest is not trusted",
        ));
    }

    let ready = bootstrap
        .ready
        .as_ref()
        .ok_or(PairingBootstrapStoreError::Corrupt(
            "pairing ready state is missing",
        ))?;
    let original = bootstrap
        .bundle
        .authorized_target()
        .map_err(|_| PairingBootstrapStoreError::WriterUnauthorized)?;
    if original.device_id != ready.writer_device_id
        || original.device_generation != ready.writer_device_generation
    {
        return Err(PairingBootstrapStoreError::WriterUnauthorized);
    }
    let current_writer = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == ready.writer_device_id
                && entry.device_generation == ready.writer_device_generation
        });
    match (ready.writer_authority, current_writer) {
        (PairingWriterAuthority::Enabled(manifest_id), Some(current_writer))
            if manifest.manifest_id == manifest_id
                && current_writer.signing_public_key == original.signing_public_key
                && current_writer.encryption_public_key == original.encryption_public_key => {}
        (PairingWriterAuthority::Disabled, None) => {}
        _ => {
            return Err(PairingBootstrapStoreError::Corrupt(
                "pairing ready writer authority mismatches current governance",
            ));
        }
    }
    Ok(())
}

struct PreparedBootstrap {
    account_id: AccountId,
    operations_by_id: BTreeMap<GovernanceOpId, GovernanceEnvelope>,
    topological_operations: Vec<GovernanceEnvelope>,
    validated_manifest: ValidatedManifest,
}

impl PreparedBootstrap {
    fn new(
        opened: &OpenedBootstrapRef<'_>,
        governance: &[GovernanceEnvelope],
    ) -> Result<Self, PairingBootstrapStoreError> {
        opened
            .bundle
            .validate_pairing_shape()
            .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
        Self::from_installed_artifact(opened, governance)
    }

    /// Validate an installed signed artifact's shape, exact closure and derived
    /// authority without re-running admission rules for a new pairing session.
    fn from_installed_artifact(
        opened: &OpenedBootstrapRef<'_>,
        governance: &[GovernanceEnvelope],
    ) -> Result<Self, PairingBootstrapStoreError> {
        let bundle = opened.bundle;
        let bootstrap_hash = derive_pairing_bootstrap_hash(bundle)
            .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
        let source = pairing_source(bundle)?;
        if opened.bootstrap_hash != bootstrap_hash
            || opened.source != source
            || opened.source_endpoint_id != bundle.source_endpoint_id
        {
            return Err(PairingBootstrapStoreError::InvalidBootstrap);
        }
        bundle
            .validate_shape()
            .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
        let account_id = bundle.manifest.id_body.account_id;
        let mut operations_by_id = BTreeMap::new();
        for operation in governance {
            if operation.unsigned.id_body.account_id != account_id
                || operations_by_id
                    .insert(operation.unsigned.governance_op_id, operation.clone())
                    .is_some()
            {
                return Err(PairingBootstrapStoreError::InvalidGovernanceClosure);
            }
        }
        validate_exact_ancestor_closure(
            &operations_by_id,
            bundle.manifest.id_body.governance_heads.as_slice(),
        )?;
        if operations_by_id
            .get(&bundle.authorization_operation_id)
            .is_none_or(|operation| operation != &bundle.authorization_operation)
        {
            return Err(PairingBootstrapStoreError::AuthorizationMismatch);
        }

        let operations = operations_by_id.values().cloned().collect::<Vec<_>>();
        let complete = validate_complete_governance(account_id, &operations)?;
        let staged_target = decode_canonical_body::<DeviceAuthorizedPayload>(
            bundle
                .authorization_operation
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .map_err(|_| PairingBootstrapStoreError::AuthorizationMismatch)?;
        let target_generation = complete
            .reduction()
            .devices
            .iter()
            .find(|device| device.device_id == staged_target.device_id)
            .and_then(|device| {
                device.generations.iter().find(|generation| {
                    generation.device_generation == staged_target.device_generation
                })
            })
            .ok_or(PairingBootstrapStoreError::AuthorityMismatch)?;
        if !(target_generation.active || target_generation.pending)
            || target_generation.authorization.as_ref() != Some(&staged_target)
            || target_generation.conflicting_authorizations
            || !target_generation.conflict_resolved
            || target_generation.selected_authorization_id
                != Some(bundle.authorization_operation_id)
        {
            return Err(PairingBootstrapStoreError::AuthorityMismatch);
        }
        let authority = complete.authority_snapshot()?;
        if !complete.reduction().rejected.is_empty()
            || complete.reduction().accepted.len() != operations.len()
            || authority.manifest() != &bundle.manifest
        {
            return Err(PairingBootstrapStoreError::AuthorityMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&bundle.manifest, &operations)?;
        let validated_manifest = catalog
            .validated_manifest(bundle.manifest.manifest_id)
            .ok_or(PairingBootstrapStoreError::AuthorityMismatch)?;
        let mut topological_operations = operations;
        topological_operations.sort_by_key(|operation| {
            (
                operation.unsigned.id_body.logical_height,
                operation.unsigned.governance_op_id,
            )
        });
        Ok(Self {
            account_id,
            operations_by_id,
            topological_operations,
            validated_manifest,
        })
    }
}

struct OpenedBootstrapRef<'a> {
    bundle: &'a PairingBootstrapBundle,
    bootstrap_hash: PairingBootstrapHash,
    source: PairingRecoveryDeviceSelector,
    source_endpoint_id: IrohEndpointId,
}

impl<'a> OpenedBootstrapRef<'a> {
    fn initial(opened: &'a OpenedPairingBootstrap) -> Result<Self, PairingBootstrapStoreError> {
        Self::from_bundle(opened.bundle())
    }

    fn durable(bundle: &'a PairingBootstrapBundle) -> Result<Self, PairingBootstrapStoreError> {
        Self::from_bundle(bundle)
    }

    fn recovery(
        opened: &'a OpenedPairingRecoveryBootstrap,
    ) -> Result<Self, PairingBootstrapStoreError> {
        let reference = Self::from_bundle(opened.bundle())?;
        let metadata = opened.metadata();
        if metadata.bootstrap_hash != reference.bootstrap_hash
            || metadata.authorization_operation_id != reference.bundle.authorization_operation_id
            || metadata.source != reference.source
            || metadata.source_endpoint_id != reference.source_endpoint_id
        {
            return Err(PairingBootstrapStoreError::InvalidBootstrap);
        }
        Ok(reference)
    }

    fn from_bundle(bundle: &'a PairingBootstrapBundle) -> Result<Self, PairingBootstrapStoreError> {
        Ok(Self {
            bundle,
            bootstrap_hash: derive_pairing_bootstrap_hash(bundle)
                .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?,
            source: pairing_source(bundle)?,
            source_endpoint_id: bundle.source_endpoint_id,
        })
    }
}

fn pairing_source(
    bundle: &PairingBootstrapBundle,
) -> Result<PairingRecoveryDeviceSelector, PairingBootstrapStoreError> {
    Ok(PairingRecoveryDeviceSelector {
        account_id: bundle.manifest.id_body.account_id,
        device_id: bundle.source_device_id,
        device_generation: bundle.source_device_generation,
    })
}

fn validate_exact_ancestor_closure(
    operations: &BTreeMap<GovernanceOpId, GovernanceEnvelope>,
    target_heads: &[GovernanceOpId],
) -> Result<(), PairingBootstrapStoreError> {
    if operations.is_empty() || target_heads.is_empty() {
        return Err(PairingBootstrapStoreError::InvalidGovernanceClosure);
    }
    let mut pending = target_heads.to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations
            .get(&operation_id)
            .ok_or(PairingBootstrapStoreError::InvalidGovernanceClosure)?;
        pending.extend(
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .copied(),
        );
    }
    if reachable.len() != operations.len() {
        return Err(PairingBootstrapStoreError::InvalidGovernanceClosure);
    }
    Ok(())
}

fn verify_durable_install(
    write: &redb::WriteTransaction,
    prepared: &PreparedBootstrap,
) -> Result<(), PairingBootstrapStoreError> {
    let current = snapshot_in_write(write, prepared.account_id)?;
    let durable = current
        .operations
        .into_iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    if prepared
        .operations_by_id
        .iter()
        .any(|(operation_id, operation)| durable.get(operation_id) != Some(operation))
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap governance is missing or changed",
        ));
    }
    let manifests = trusted_snapshot_in_write(write, prepared.account_id)?;
    if !manifests
        .iter()
        .any(|manifest| manifest == prepared.validated_manifest.manifest())
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap trusted manifest is missing",
        ));
    }
    Ok(())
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
pub enum PairingBootstrapStoreError {
    #[error("pairing bootstrap body is invalid")]
    InvalidBootstrap,
    #[error("pairing bootstrap governance is not the exact target ancestor closure")]
    InvalidGovernanceClosure,
    #[error("pairing bootstrap authorization does not match governance")]
    AuthorizationMismatch,
    #[error("pairing bootstrap governance and manifest authority do not match")]
    AuthorityMismatch,
    #[error("pairing bootstrap conflicts with existing account state")]
    ExistingAccountState,
    #[error("pairing bootstrap conflicts with an existing install")]
    InstallConflict,
    #[error("pending paired identity is missing")]
    PendingIdentityMissing,
    #[error("pending paired identity does not match the pairing bootstrap")]
    PendingIdentityMismatch,
    #[error("pairing bootstrap storage quota is exceeded")]
    InstallQuotaExceeded,
    #[error("history-unavailable pairing state requires durable catch-up evidence")]
    HistoryEvidenceMissing,
    #[error("local device writer remains disabled while pairing catch-up is incomplete")]
    WriterCatchingUp,
    #[error("local writer does not match the paired ready device authority")]
    WriterUnauthorized,
    #[error("pairing ready state conflicts with the durable state")]
    ReadyConflict,
    #[error("pairing bootstrap state changed after preparation")]
    PreparedStateChanged,
    #[error("pairing bootstrap storage is corrupt: {0}")]
    Corrupt(&'static str),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    CompleteGovernance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    ManifestCatalog(#[from] ManifestCatalogError),
    #[error(transparent)]
    ManifestStore(#[from] ManifestStoreError),
    #[error(transparent)]
    Vault(#[from] crate::VaultAccessError),
    #[error(transparent)]
    Store(#[from] StoreError),
}
