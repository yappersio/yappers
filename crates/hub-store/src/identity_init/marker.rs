use std::{fs::OpenOptions, io::Write, path::Path};

use hub_core::{
    governance::GovernanceEnvelope,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::DeviceManifest,
};
use hub_crypto::VaultRecordKind;
use hub_viewbase::validate_complete_governance;
use redb::ReadableDatabase;
use serde::{Deserialize, Serialize};

use crate::{
    Store, StoreError, StoreResult, VaultKey,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

pub(super) const MARKER_FILE: &str = "identity.current";
const MARKER_TEMP_FILE: &str = "identity.current.tmp";
const MARKER_MAGIC: &[u8; 8] = b"HUBIDENT";
/// bound: object -- the size of one item; nothing accumulates.
const MAX_MARKER_BYTES: usize = 512;
/// The marker's format version, written first in its body.
const MARKER_VERSION: u16 = 1;
/// The store health entry a restored identity's failed history audit is noted under.
const RESTORED_HISTORY_TABLE: &str = "local_identity";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalIdentity {
    kind: LocalIdentityKind,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance_op_id: GovernanceOpId,
    manifest_id: ManifestId,
    iroh_endpoint_id: IrohEndpointId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LocalIdentityKind {
    Root = 1,
    Paired = 2,
    Restored = 3,
}

impl LocalIdentity {
    pub(crate) fn from_restored_authority(
        authorization: &GovernanceEnvelope,
        manifest: &DeviceManifest,
    ) -> StoreResult<Self> {
        let payload = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceAuthorizedPayload,
        >(authorization.unsigned.id_body.action_payload.as_slice())
        .map_err(|error| {
            super::canonical_identity_error(error, "restored device authorization payload")
        })?;
        let device = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|device| {
                device.device_id == payload.device_id
                    && device.device_generation == payload.device_generation
            })
            .ok_or(StoreError::IdentityInitCorrupt(
                "restored device is not active",
            ))?;
        if authorization.unsigned.id_body.account_id != manifest.id_body.account_id
            || authorization.unsigned.id_body.parents.is_empty()
            || device.iroh_endpoint_id != payload.iroh_endpoint_id
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restored authority has no old history",
            ));
        }
        Ok(Self {
            kind: LocalIdentityKind::Restored,
            account_id: manifest.id_body.account_id,
            device_id: device.device_id,
            device_generation: device.device_generation,
            governance_op_id: authorization.unsigned.governance_op_id,
            manifest_id: manifest.manifest_id,
            iroh_endpoint_id: device.iroh_endpoint_id,
        })
    }
    pub(super) fn from_initial_authority(
        authorization: &GovernanceEnvelope,
        manifest: &DeviceManifest,
    ) -> StoreResult<Self> {
        let account_id = authorization.unsigned.id_body.account_id;
        let governance =
            validate_complete_governance(account_id, std::slice::from_ref(authorization)).map_err(
                |_| StoreError::IdentityInitCorrupt("local identity authority is invalid"),
            )?;
        let derived = governance
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("local identity manifest is unavailable"))?
            .manifest()
            .clone();
        if &derived != manifest {
            return Err(StoreError::IdentityInitCorrupt(
                "local identity authority and manifest differ",
            ));
        }
        let [device] = manifest.id_body.active_devices.as_slice() else {
            return Err(StoreError::IdentityInitCorrupt(
                "local identity manifest must contain one device",
            ));
        };
        Ok(Self {
            kind: LocalIdentityKind::Root,
            account_id,
            device_id: device.device_id,
            device_generation: device.device_generation,
            governance_op_id: authorization.unsigned.governance_op_id,
            manifest_id: manifest.manifest_id,
            iroh_endpoint_id: device.iroh_endpoint_id,
        })
    }

    pub(super) fn from_paired_bootstrap(
        bootstrap: &crate::PairingBootstrapSnapshot,
        manifest: &DeviceManifest,
    ) -> StoreResult<Self> {
        let account_id = bootstrap
            .bundle
            .manifest
            .decode()
            .map_err(|error| {
                super::canonical_identity_error(error, "paired bootstrap manifest is invalid")
            })?
            .id_body
            .account_id;
        let ready = bootstrap.ready.ok_or(StoreError::IdentityInitCorrupt(
            "paired local identity bootstrap is not ready",
        ))?;
        if bootstrap.stage != crate::PairingBootstrapStage::Ready
            || manifest.id_body.account_id != account_id
            || ready.ready_manifest_id != manifest.manifest_id
        {
            return Err(StoreError::IdentityInitCorrupt(
                "paired local identity ready authority differs",
            ));
        }
        let device = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|device| {
                device.device_id == ready.writer_device_id
                    && device.device_generation == ready.writer_device_generation
            })
            .ok_or(StoreError::IdentityInitCorrupt(
                "paired local identity device is not active",
            ))?;
        Ok(Self {
            kind: LocalIdentityKind::Paired,
            account_id,
            device_id: device.device_id,
            device_generation: device.device_generation,
            governance_op_id: bootstrap
                .bundle
                .authorization_operation
                .unsigned
                .governance_op_id,
            manifest_id: manifest.manifest_id,
            iroh_endpoint_id: device.iroh_endpoint_id,
        })
    }

    #[must_use]
    pub const fn kind(self) -> LocalIdentityKind {
        self.kind
    }

    #[must_use]
    pub const fn account_id(self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn device_id(self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub const fn device_generation(self) -> u32 {
        self.device_generation
    }

    #[must_use]
    pub const fn governance_op_id(self) -> GovernanceOpId {
        self.governance_op_id
    }

    #[must_use]
    pub const fn manifest_id(self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn iroh_endpoint_id(self) -> IrohEndpointId {
        self.iroh_endpoint_id
    }
}

pub(crate) fn ensure(store: &Store, identity: &LocalIdentity) -> StoreResult<()> {
    let encoded = encode(identity)?;
    let path = store.data_dir().join(MARKER_FILE);
    if let Some(existing) = read_optional(&path)? {
        if existing == encoded {
            return Ok(());
        }
        return Err(StoreError::IdentityInitConflict);
    }
    remove_stale_temp(store.data_dir())?;
    let temp = store.data_dir().join(MARKER_TEMP_FILE);
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|source| super::identity_io("create marker", &temp, source))?;
    file.write_all(&super::seal_identity_file(
        store.data_dir(),
        MARKER_FILE,
        &encoded,
    )?)
    .map_err(|source| super::identity_io("write marker", &temp, source))?;
    file.sync_all()
        .map_err(|source| super::identity_io("sync marker", &temp, source))?;
    move_file(&temp, &path, MoveFileMode::PublishNew)
        .map_err(|source| super::identity_io("publish marker", &path, source))?;
    sync_parent(store.data_dir())
        .map_err(|source| super::identity_io("sync identity directory", store.data_dir(), source))
}

pub(super) fn load(store: &Store) -> StoreResult<Option<LocalIdentity>> {
    read_optional(&store.data_dir().join(MARKER_FILE))?
        .as_deref()
        .map(decode)
        .transpose()
}

/// Reads an old folder's identity marker without opening its store.
pub(crate) fn load_at(data_dir: &Path) -> StoreResult<Option<LocalIdentity>> {
    read_optional(&data_dir.join(MARKER_FILE))?
        .as_deref()
        .map(decode)
        .transpose()
}

pub(super) fn load_and_audit(store: &Store) -> StoreResult<Option<LocalIdentity>> {
    let identity = load(store)?;
    if let Some(identity) = identity {
        audit_identity(store, identity)?;
    } else if super::paired::has_pending(store)? || store.pending_account_restore()?.is_some() {
        return Ok(None);
    } else if store.vault().has_any_records()? {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity marker is missing",
        ));
    }
    Ok(identity)
}

pub(crate) fn audit(store: &Store) -> StoreResult<()> {
    if let Some(identity) = load(store)? {
        audit_identity(store, identity)?;
    }
    Ok(())
}

fn audit_identity(store: &Store, identity: LocalIdentity) -> StoreResult<()> {
    store
        .vault()
        .load(VaultKey::new(identity.account_id, VaultRecordKind::Device))?;
    if matches!(
        identity.kind,
        LocalIdentityKind::Root | LocalIdentityKind::Restored
    ) {
        store
            .vault()
            .load(VaultKey::new(identity.account_id, VaultRecordKind::Root))?;
    }
    let authorization = store
        .governance()
        .get(identity.account_id, identity.governance_op_id)
        .map_err(super::map_governance_error)?;
    let manifest = store
        .manifests()
        .get_trusted(identity.account_id, identity.manifest_id)
        .map_err(super::map_manifest_error)?
        .ok_or(StoreError::IdentityInitCorrupt(
            "local identity manifest is missing",
        ))?;
    let Some(authorization) = authorization else {
        return audit_checkpointed_identity(store, identity, &manifest);
    };
    let durable = match identity.kind {
        LocalIdentityKind::Restored => {
            audit_restored_history(store, identity)?;
            LocalIdentity::from_restored_authority(&authorization, &manifest)?
        }
        LocalIdentityKind::Root => {
            LocalIdentity::from_initial_authority(&authorization, &manifest)?
        }
        LocalIdentityKind::Paired => {
            let bootstrap = store
                .pairing_bootstraps()
                .get(identity.account_id)
                .map_err(|_| {
                    StoreError::IdentityInitCorrupt("paired local identity bootstrap is invalid")
                })?
                .ok_or(StoreError::IdentityInitCorrupt(
                    "paired local identity bootstrap is missing",
                ))?;
            if bootstrap.bundle.authorization_operation != authorization {
                return Err(StoreError::IdentityInitCorrupt(
                    "paired local identity authorization differs",
                ));
            }
            LocalIdentity::from_paired_bootstrap(&bootstrap, &manifest)?
        }
    };
    if durable != identity {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity marker does not match durable authority",
        ));
    }
    Ok(())
}

/// The identity of a device whose authorization was pruned below the account's base governance
/// checkpoint: a stored checkpoint states the authorization as the device generation's
/// selected one (Blocker 2, option C), and the identity's own manifest, kept as trusted when
/// the identity was written, lists the device as the marker names it.
fn audit_checkpointed_identity(
    store: &Store,
    identity: LocalIdentity,
    manifest: &DeviceManifest,
) -> StoreResult<()> {
    let read = store.database().begin_read()?;
    let snapshot = crate::governance::snapshot_in_read(&read, identity.account_id)
        .map_err(super::map_governance_error)?;
    drop(read);
    if !checkpoint_states_authorization(&snapshot.operations, identity) {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity authorization is missing",
        ));
    }
    if identity.kind == LocalIdentityKind::Paired {
        let bootstrap = store
            .pairing_bootstraps()
            .get(identity.account_id)
            .map_err(|_| {
                StoreError::IdentityInitCorrupt("paired local identity bootstrap is invalid")
            })?
            .ok_or(StoreError::IdentityInitCorrupt(
                "paired local identity bootstrap is missing",
            ))?;
        if bootstrap
            .bundle
            .authorization_operation
            .unsigned
            .governance_op_id
            != identity.governance_op_id
        {
            return Err(StoreError::IdentityInitCorrupt(
                "paired local identity authorization differs",
            ));
        }
    }
    let listed = manifest.id_body.account_id == identity.account_id
        && manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == identity.device_id
                    && device.device_generation == identity.device_generation
                    && device.iroh_endpoint_id == identity.iroh_endpoint_id
            });
    if !listed {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity marker does not match durable authority",
        ));
    }
    Ok(())
}

/// Whether a stored governance checkpoint states `identity`'s authorization as the selected
/// authorization of its device generation.
fn checkpoint_states_authorization(
    operations: &[GovernanceEnvelope],
    identity: LocalIdentity,
) -> bool {
    let generation = usize::try_from(identity.device_generation)
        .ok()
        .and_then(|generation| generation.checked_sub(1));
    operations.iter().any(|operation| {
        let body = &operation.unsigned.id_body;
        body.action_kind == hub_core::wire::GovernanceActionKind::CHECKPOINT
            && hub_core::codec::decode_canonical_body::<
                hub_core::governance::GovernanceCheckpointPayload,
            >(body.action_payload.as_slice())
            .is_ok_and(|payload| {
                payload.devices.as_slice().iter().any(|device| {
                    device.device_id == identity.device_id
                        && generation
                            .and_then(|index| device.generations.as_slice().get(index))
                            .is_some_and(|state| {
                                state.selected_authorization_id == Some(identity.governance_op_id)
                            })
                })
            })
    })
}

/// Re-validates the account's complete history around a restored
/// authorization. The marker is no authority of its own: the network start
/// checks the current device against current governance before it signs or
/// connects. So a history that fails here is reported as degraded rather
/// than refusing to open the store; the authorization and manifest the
/// marker names must still exist and match it.
///
/// Code review C2-02: an unchanged history is audited once, not on every read: the audit
/// completed last is kept by [`RestoredHistoryAudit`], and the next one runs only when its key
/// moved.
fn audit_restored_history(store: &Store, identity: LocalIdentity) -> StoreResult<()> {
    let (generation, read) = {
        let database = store.database();
        (database.generation(), database.begin_read()?)
    };
    // A frontier that does not read is no key: the audit runs and reports it.
    let key = crate::governance::persisted_frontier_token_in_read(&read, identity.account_id)
        .ok()
        .map(|frontier| RestoredHistoryAudit {
            identity,
            generation,
            frontier,
        });
    if key.is_some() && *lock_audit(store) == key {
        return Ok(());
    }
    #[cfg(test)]
    store
        .restored_history_audits
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let finding = match crate::governance::snapshot_in_read(&read, identity.account_id) {
        Err(error) => Some(format!(
            "restored history unreadable: {}",
            super::map_governance_error(error)
        )),
        Ok(snapshot) => {
            match validate_complete_governance(identity.account_id, &snapshot.operations) {
                Err(_) => Some("restored complete authority is invalid".to_owned()),
                Ok(complete)
                    if !complete
                        .reduction()
                        .accepted
                        .iter()
                        .any(|op| op.governance_op_id == identity.governance_op_id)
                        && !checkpoint_states_authorization(&snapshot.operations, identity) =>
                {
                    Some("restored authorization is ineffective".to_owned())
                }
                Ok(_) => None,
            }
        }
    };
    drop(read);
    if let Some(reason) = finding {
        // `local_identity` runs this audit on every read: note each finding once.
        let noted = store
            .table_findings()
            .iter()
            .any(|finding| finding.table == RESTORED_HISTORY_TABLE && finding.reason == reason);
        if !noted {
            store.note_table_health(
                RESTORED_HISTORY_TABLE,
                crate::store_health::StoreTableState::Degraded,
                reason,
            );
        }
    }
    if let Some(key) = key {
        *lock_audit(store) = Some(key);
    }
    Ok(())
}

/// What a completed restored-history audit read: the identity, the database generation and
/// the account's persisted governance frontier. Governance only grows by appends, and each
/// moves the frontier; a reopen after an I/O error moves the generation, and a new store
/// starts with none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RestoredHistoryAudit {
    identity: LocalIdentity,
    generation: u64,
    frontier: Vec<GovernanceOpId>,
}

fn lock_audit(store: &Store) -> std::sync::MutexGuard<'_, Option<RestoredHistoryAudit>> {
    store
        .restored_history_audit
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Serialize, Deserialize)]
struct MarkerWire {
    version: u16,
    kind: u8,
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance_op_id: GovernanceOpId,
    manifest_id: ManifestId,
    iroh_endpoint_id: IrohEndpointId,
}

fn encode(identity: &LocalIdentity) -> StoreResult<Vec<u8>> {
    let wire = MarkerWire {
        version: MARKER_VERSION,
        kind: identity.kind as u8,
        account_id: identity.account_id,
        device_id: identity.device_id,
        device_generation: identity.device_generation,
        governance_op_id: identity.governance_op_id,
        manifest_id: identity.manifest_id,
        iroh_endpoint_id: identity.iroh_endpoint_id,
    };
    let body = postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("local identity encoding failed"))?;
    let mut encoded = Vec::with_capacity(MARKER_MAGIC.len() + body.len());
    encoded.extend_from_slice(MARKER_MAGIC);
    encoded.extend_from_slice(&body);
    if encoded.len() > MAX_MARKER_BYTES {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity marker exceeds its limit",
        ));
    }
    Ok(encoded)
}

fn decode(encoded: &[u8]) -> StoreResult<LocalIdentity> {
    if encoded.len() > MAX_MARKER_BYTES || !encoded.starts_with(MARKER_MAGIC) {
        return Err(StoreError::IdentityInitCorrupt(
            "invalid local identity marker header",
        ));
    }
    let body = &encoded[MARKER_MAGIC.len()..];
    // The leading version is the marker's reader level: a newer app's marker is good data this
    // build cannot read, never a damaged one.
    let (version, _) = postcard::take_from_bytes::<u16>(body)
        .map_err(|_| StoreError::IdentityInitCorrupt("local identity decoding failed"))?;
    if version > MARKER_VERSION {
        return Err(StoreError::NeedsNewerApp("the local identity marker"));
    }
    let (wire, trailing) = postcard::take_from_bytes::<MarkerWire>(body)
        .map_err(|_| StoreError::IdentityInitCorrupt("local identity decoding failed"))?;
    let kind = match wire.kind {
        1 => LocalIdentityKind::Root,
        2 => LocalIdentityKind::Paired,
        3 => LocalIdentityKind::Restored,
        _ => {
            return Err(StoreError::IdentityInitCorrupt(
                "invalid local identity marker kind",
            ));
        }
    };
    if wire.version != MARKER_VERSION || wire.device_generation == 0 || !trailing.is_empty() {
        return Err(StoreError::IdentityInitCorrupt(
            "invalid local identity marker fields",
        ));
    }
    if postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("local identity encoding failed"))?
        != body
    {
        return Err(StoreError::IdentityInitCorrupt(
            "local identity marker is not canonical",
        ));
    }
    Ok(LocalIdentity {
        kind,
        account_id: wire.account_id,
        device_id: wire.device_id,
        device_generation: wire.device_generation,
        governance_op_id: wire.governance_op_id,
        manifest_id: wire.manifest_id,
        iroh_endpoint_id: wire.iroh_endpoint_id,
    })
}

/// The opened marker at `path` (sealed at rest, ADR 0067).
fn read_optional(path: &Path) -> StoreResult<Option<Vec<u8>>> {
    super::read_optional_with_limit(path, MAX_MARKER_BYTES)
}

fn remove_stale_temp(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(MARKER_TEMP_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => sync_parent(data_dir)
            .map_err(|source| super::identity_io("sync identity directory", data_dir, source)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(super::identity_io("remove stale marker", &path, source)),
    }
}
