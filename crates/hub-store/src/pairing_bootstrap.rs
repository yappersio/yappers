//! Atomic root-free pairing bootstrap installation and catch-up state.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceAuthorizedPayload, RootGovernanceEnvelope},
    ids::{AccountId, GovernanceOpId},
    pairing_bootstrap::PairingBootstrapBundle,
    pairing_recovery::PairingRecoveryDeviceSelector,
};
use hub_viewbase::{
    CompleteGovernanceError, GovernanceAuthoritySnapshot, ManifestCatalog, ManifestCatalogError,
    ManifestError, ValidatedManifest, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, Store, StoreError,
    TransportBindingStoreError,
    governance::{install_closure_in_empty_account_in_write, snapshot_in_read, snapshot_in_write},
    manifest::{put_trusted_in_write, trusted_snapshot_in_read, trusted_snapshot_in_write},
    schema,
    transport_binding::{
        install_pairing_baselines_in_write, verify_pairing_baselines_in_read,
        verify_pairing_baselines_in_write,
    },
};

mod pending;
mod ready;
mod value;

pub use ready::{PairingReadyState, PairingWriterAuthority, PairingWriterManifestOutcome};
pub(crate) use ready::{
    PairingWriterSelector, advance_writer_manifest_in_write, enforce_writer_in_write,
    enforce_writer_selector_in_write, mark_ready_in_write, target_device,
};
use value::{decode_value, encode_value};

const MAX_PAIRING_BOOTSTRAPS_TOTAL: usize = 64;
const MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL: usize = 16 * 1024 * 1024;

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
        account_id: AccountId,
    ) -> Result<(), PairingBootstrapStoreError> {
        self.update_catch_up_stage(account_id, PairingBootstrapStage::HistoryUnavailable)
    }

    pub fn mark_catching_up(
        &self,
        account_id: AccountId,
    ) -> Result<(), PairingBootstrapStoreError> {
        self.update_catch_up_stage(account_id, PairingBootstrapStage::CatchingUp)
    }

    fn update_catch_up_stage(
        &self,
        account_id: AccountId,
        stage: PairingBootstrapStage,
    ) -> Result<(), PairingBootstrapStoreError> {
        debug_assert!(stage.is_catching_up());
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_write(&mut write)?;
        let mut snapshot = bootstrap_snapshot_in_write(&write, account_id)?
            .ok_or(PairingBootstrapStoreError::InvalidBootstrap)?;
        if snapshot.stage == PairingBootstrapStage::Ready {
            return Ok(());
        }
        if snapshot.stage == stage {
            return Ok(());
        }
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
        snapshot.stage = stage;
        let encoded = encode_value(&snapshot)?;
        write
            .open_table(schema::PAIRING_BOOTSTRAPS)
            .map_err(StoreError::from)?
            .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn install(
        &self,
        bundle: &PairingBootstrapBundle,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let prepared = PreparedBootstrap::new(bundle, governance)?;
        self.install_prepared(bundle, &prepared)
    }

    pub fn install_for_pending_identity(
        &self,
        bundle: &PairingBootstrapBundle,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pending = self
            .store
            .pending_paired_identity()?
            .ok_or(PairingBootstrapStoreError::PendingIdentityMissing)?;
        let source = &bundle.source_transport_binding.unsigned;
        bundle
            .validate_for_recovery(
                pending.transcript(),
                pending.proposal(),
                PairingRecoveryDeviceSelector {
                    account_id: source.account_id,
                    device_id: source.device_id,
                    device_generation: source.device_generation,
                },
                source.iroh_endpoint_id,
            )
            .map_err(|_| PairingBootstrapStoreError::PendingIdentityMismatch)?;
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
        let prepared = PreparedBootstrap::new(bundle, governance)?;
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
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_write(&mut write)?;

        let (existing, usage) = {
            let table = write
                .open_table(schema::PAIRING_BOOTSTRAPS)
                .map_err(StoreError::from)?;
            let existing = table
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_value(value.value(), account_id))
                .transpose()?;
            (existing, audit_table(&table)?)
        };
        if let Some(existing) = existing {
            if existing.bundle != *bundle {
                return Err(PairingBootstrapStoreError::InstallConflict);
            }
            verify_durable_install(&write, prepared)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(PairingBootstrapInstallOutcome::AlreadyInstalled);
        }

        let current = snapshot_in_write(&write, account_id)?;
        if !current.operations.is_empty() || !current.frontier.is_empty() {
            return Err(PairingBootstrapStoreError::ExistingAccountState);
        }

        install_closure_in_empty_account_in_write(
            &write,
            &prepared.topological_operations,
            bundle.manifest.id_body.governance_heads.as_slice(),
        )?;
        let manifest = put_trusted_in_write(&write, &prepared.validated_manifest)?;
        debug_assert!(matches!(manifest, ManifestPutOutcome::Inserted));
        install_pairing_baselines_in_write(&write, &prepared.authority)?;

        let snapshot = PairingBootstrapSnapshot {
            stage: PairingBootstrapStage::CatchingUp,
            ready: None,
            bundle: bundle.clone(),
        };
        let encoded = encode_value(&snapshot)?;
        if usage.rows >= MAX_PAIRING_BOOTSTRAPS_TOTAL
            || usage
                .bytes
                .checked_add(encoded.len())
                .is_none_or(|bytes| bytes > MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL)
        {
            return Err(PairingBootstrapStoreError::InstallQuotaExceeded);
        }
        write
            .open_table(schema::PAIRING_BOOTSTRAPS)
            .map_err(StoreError::from)?
            .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(PairingBootstrapInstallOutcome::Installed)
    }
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
            let prepared = PreparedBootstrap::new(&bootstrap.bundle, &closure)?;
            verify_durable_install_in_read(&read, &prepared, &durable)?;
        }
        Ok(())
    })();
    result.map_err(|error| match error {
        PairingBootstrapStoreError::Store(error) => error,
        _ => StoreError::Corrupt("pairing bootstrap startup audit failed"),
    })
}

fn select_exact_ancestor_closure(
    governance: &[RootGovernanceEnvelope],
    target_heads: &[GovernanceOpId],
) -> Result<Vec<RootGovernanceEnvelope>, PairingBootstrapStoreError> {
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
    verify_pairing_baselines_in_read(read, &prepared.authority)?;
    Ok(())
}

struct PreparedBootstrap {
    account_id: AccountId,
    operations_by_id: BTreeMap<GovernanceOpId, RootGovernanceEnvelope>,
    topological_operations: Vec<RootGovernanceEnvelope>,
    authority: GovernanceAuthoritySnapshot,
    validated_manifest: ValidatedManifest,
}

impl PreparedBootstrap {
    fn new(
        bundle: &PairingBootstrapBundle,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<Self, PairingBootstrapStoreError> {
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
        if !target_generation.active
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
            authority,
            validated_manifest,
        })
    }
}

fn validate_exact_ancestor_closure(
    operations: &BTreeMap<GovernanceOpId, RootGovernanceEnvelope>,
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
    verify_pairing_baselines_in_write(write, &prepared.authority)?;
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
    TransportBinding(#[from] TransportBindingStoreError),
    #[error(transparent)]
    Vault(#[from] crate::VaultAccessError),
    #[error(transparent)]
    Store(#[from] StoreError),
}
