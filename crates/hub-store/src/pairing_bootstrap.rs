//! Atomic root-free pairing bootstrap installation and catch-up state.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{DeviceAuthorizedPayload, RootGovernanceEnvelope},
    ids::{AccountId, DeviceId, GovernanceOpId},
    pairing_bootstrap::PairingBootstrapBundle,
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

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 8;
const MAX_PAIRING_BOOTSTRAPS_TOTAL: usize = 64;
const MAX_PAIRING_BOOTSTRAP_BYTES_TOTAL: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum PairingBootstrapStage {
    CatchingUp = 1,
}

impl PairingBootstrapStage {
    fn from_u16(value: u16) -> Result<Self, PairingBootstrapStoreError> {
        match value {
            1 => Ok(Self::CatchingUp),
            _ => Err(PairingBootstrapStoreError::Corrupt(
                "pairing bootstrap stage is invalid",
            )),
        }
    }
}

pub(crate) fn enforce_writer_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), PairingBootstrapStoreError> {
    let table = write
        .open_table(schema::PAIRING_BOOTSTRAPS)
        .map_err(StoreError::from)?;
    if let Some(value) = table
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
    {
        let bootstrap = decode_value(value.value(), account_id)?;
        debug_assert_eq!(bootstrap.stage, PairingBootstrapStage::CatchingUp);
        return Err(PairingBootstrapStoreError::WriterCatchingUp);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingBootstrapSnapshot {
    pub stage: PairingBootstrapStage,
    pub bundle: PairingBootstrapBundle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PairingTargetDevice {
    pub(crate) device_id: DeviceId,
    pub(crate) device_generation: u32,
}

pub(crate) fn target_device(
    snapshot: &PairingBootstrapSnapshot,
) -> Result<PairingTargetDevice, PairingBootstrapStoreError> {
    let payload = decode_canonical_body::<DeviceAuthorizedPayload>(
        snapshot
            .bundle
            .authorization_operation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    Ok(PairingTargetDevice {
        device_id: payload.device_id,
        device_generation: payload.device_generation,
    })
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

    pub fn install(
        &self,
        bundle: &PairingBootstrapBundle,
        governance: &[RootGovernanceEnvelope],
    ) -> Result<PairingBootstrapInstallOutcome, PairingBootstrapStoreError> {
        let prepared = PreparedBootstrap::new(bundle, governance)?;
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
            verify_durable_install(&write, &prepared)?;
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

fn encode_value(
    snapshot: &PairingBootstrapSnapshot,
) -> Result<Vec<u8>, PairingBootstrapStoreError> {
    let bundle = encode_canonical_body(&snapshot.bundle)
        .map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    let length =
        u32::try_from(bundle.len()).map_err(|_| PairingBootstrapStoreError::InvalidBootstrap)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + bundle.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&(snapshot.stage as u16).to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(&bundle);
    Ok(encoded)
}

fn decode_value(
    encoded: &[u8],
    account_id: AccountId,
) -> Result<PairingBootstrapSnapshot, PairingBootstrapStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap value is truncated",
        ));
    }
    let version = u16::from_be_bytes(encoded[0..2].try_into().expect("fixed version"));
    let stage = u16::from_be_bytes(encoded[2..4].try_into().expect("fixed stage"));
    let length = u32::from_be_bytes(encoded[4..8].try_into().expect("fixed length")) as usize;
    if version != VALUE_VERSION
        || VALUE_HEADER_BYTES
            .checked_add(length)
            .is_none_or(|expected| encoded.len() != expected)
    {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap value layout is invalid",
        ));
    }
    let bundle = decode_canonical_body::<PairingBootstrapBundle>(&encoded[VALUE_HEADER_BYTES..])
        .map_err(|_| PairingBootstrapStoreError::Corrupt("pairing bootstrap body is invalid"))?;
    if bundle.manifest.id_body.account_id != account_id {
        return Err(PairingBootstrapStoreError::Corrupt(
            "pairing bootstrap account key mismatches body",
        ));
    }
    Ok(PairingBootstrapSnapshot {
        stage: PairingBootstrapStage::from_u16(stage)?,
        bundle,
    })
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
    #[error("pairing bootstrap storage quota is exceeded")]
    InstallQuotaExceeded,
    #[error("local device writer remains disabled while pairing catch-up is incomplete")]
    WriterCatchingUp,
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
    Store(#[from] StoreError),
}
