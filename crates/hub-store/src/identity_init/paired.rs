use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use hub_core::ids::{DeviceId, IrohEndpointId};
use hub_crypto::{VaultRecord, VaultRecordKind};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, StoreResult};

use super::{marker, publish_pending, read_optional, sync_parent};

const JOURNAL_FILE: &str = "paired-identity.pending";
const JOURNAL_TEMP_FILE: &str = "paired-identity.pending.tmp";
const JOURNAL_MAGIC: &[u8; 8] = b"HUBPAIR\0";
const MAX_JOURNAL_BYTES: usize = 20 * 1024;

pub(super) fn has_pending(store: &Store) -> StoreResult<bool> {
    Ok(read_optional(&store.data_dir().join(JOURNAL_FILE))?.is_some())
}

#[derive(Clone, Debug)]
pub struct PairedIdentity {
    device_vault: VaultRecord,
    device_id: DeviceId,
    device_generation: u32,
    iroh_endpoint_id: IrohEndpointId,
}

impl PairedIdentity {
    pub fn new(
        device_vault: VaultRecord,
        device_id: DeviceId,
        device_generation: u32,
        iroh_endpoint_id: IrohEndpointId,
    ) -> StoreResult<Self> {
        if device_vault.kind() != VaultRecordKind::Device || device_generation == 0 {
            return Err(StoreError::IdentityInitCorrupt(
                "paired identity device vault or selector is invalid",
            ));
        }
        Ok(Self {
            device_vault,
            device_id,
            device_generation,
            iroh_endpoint_id,
        })
    }

    #[must_use]
    pub fn account_id(&self) -> hub_core::ids::AccountId {
        self.device_vault.account_id()
    }

    #[must_use]
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub const fn device_generation(&self) -> u32 {
        self.device_generation
    }

    #[must_use]
    pub const fn iroh_endpoint_id(&self) -> IrohEndpointId {
        self.iroh_endpoint_id
    }
}

impl Store {
    pub fn pending_paired_identity(&self) -> StoreResult<Option<PairedIdentity>> {
        remove_stale_temp(self.data_dir())?;
        read_optional(&self.data_dir().join(JOURNAL_FILE))?
            .map(|encoded| decode(&encoded))
            .transpose()
    }

    pub fn stage_paired_identity(&self, paired: &PairedIdentity) -> StoreResult<()> {
        let _backup_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::account_backup::ensure_absent(self)?;
        if self.data_dir().join(super::JOURNAL_FILE).exists() {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(existing) = marker::load(self)? {
            let prepared = prepare_ready(self, paired)?.ok_or(StoreError::IdentityInitCorrupt(
                "paired bootstrap is not ready",
            ))?;
            return if existing == prepared {
                super::ensure_vault(self, &paired.device_vault)
            } else {
                Err(StoreError::IdentityInitConflict)
            };
        }
        let journal_path = self.data_dir().join(JOURNAL_FILE);
        let encoded = encode(paired)?;
        if let Some(existing) = read_optional(&journal_path)? {
            if existing != encoded {
                return Err(StoreError::IdentityInitConflict);
            }
            super::ensure_vault(self, &paired.device_vault)?;
            return recover_pending(self);
        }
        if self.vault().has_any_records()? {
            return Err(StoreError::IdentityInitConflict);
        }
        stage(self.data_dir(), &encoded)?;
        super::ensure_vault(self, &paired.device_vault)?;
        recover_pending(self)
    }

    pub fn finalize_paired_identity(&self) -> StoreResult<super::LocalIdentity> {
        recover_pending(self)?;
        self.local_identity()?
            .ok_or(StoreError::IdentityInitCorrupt(
                "paired local identity is not ready",
            ))
    }

    pub fn install_paired_identity(
        &self,
        paired: &PairedIdentity,
    ) -> StoreResult<super::LocalIdentity> {
        self.stage_paired_identity(paired)?;
        self.finalize_paired_identity()
    }
}

pub(super) fn recover_pending(store: &Store) -> StoreResult<()> {
    remove_stale_temp(store.data_dir())?;
    let path = store.data_dir().join(JOURNAL_FILE);
    let Some(encoded) = read_optional(&path)? else {
        return Ok(());
    };
    if store.data_dir().join(super::JOURNAL_FILE).exists() {
        return Err(StoreError::IdentityInitConflict);
    }
    let paired = decode(&encoded)?;
    super::ensure_vault(store, &paired.device_vault)?;
    let Some(identity) = prepare_ready(store, &paired)? else {
        return Ok(());
    };
    marker::ensure(store, &identity)?;
    remove_journal(store.data_dir())
}

fn prepare_ready(
    store: &Store,
    paired: &PairedIdentity,
) -> StoreResult<Option<super::LocalIdentity>> {
    let account_id = paired.device_vault.account_id();
    let bootstrap = store
        .pairing_bootstraps()
        .get(account_id)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired bootstrap is invalid"))?
        .ok_or(StoreError::IdentityInitCorrupt(
            "paired bootstrap is missing",
        ))?;
    let Some(ready) = bootstrap.ready else {
        return Ok(None);
    };
    let manifest_id = ready.ready_manifest_id;
    let manifest = store
        .manifests()
        .get_trusted(account_id, manifest_id)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired manifest is invalid"))?
        .ok_or(StoreError::IdentityInitCorrupt(
            "paired manifest is missing",
        ))?;
    let identity = super::LocalIdentity::from_paired_bootstrap(&bootstrap, &manifest)?;
    if identity.device_id() != paired.device_id
        || identity.device_generation() != paired.device_generation
        || identity.iroh_endpoint_id() != paired.iroh_endpoint_id
    {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity selector does not match ready authority",
        ));
    }
    Ok(Some(identity))
}

fn stage(data_dir: &Path, encoded: &[u8]) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    if let Some(existing) = read_optional(&path)? {
        return if existing == encoded {
            Ok(())
        } else {
            Err(StoreError::IdentityInitConflict)
        };
    }
    remove_stale_temp(data_dir)?;
    let temp = data_dir.join(JOURNAL_TEMP_FILE);
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|source| super::identity_io("create paired marker", &temp, source))?;
    file.write_all(encoded)
        .map_err(|source| super::identity_io("write paired marker", &temp, source))?;
    file.sync_all()
        .map_err(|source| super::identity_io("sync paired marker", &temp, source))?;
    publish_pending(&temp, &path)
        .map_err(|source| super::identity_io("publish paired marker", &path, source))?;
    sync_parent(data_dir)
        .map_err(|source| super::identity_io("sync paired identity directory", data_dir, source))
}

fn encode(paired: &PairedIdentity) -> StoreResult<Vec<u8>> {
    let wire = PairedIdentityWire {
        version: 1,
        device_vault: paired
            .device_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        device_id: paired.device_id,
        device_generation: paired.device_generation,
        iroh_endpoint_id: paired.iroh_endpoint_id,
    };
    let body = postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("paired identity encoding failed"))?;
    let mut encoded = Vec::with_capacity(JOURNAL_MAGIC.len() + body.len());
    encoded.extend_from_slice(JOURNAL_MAGIC);
    encoded.extend_from_slice(&body);
    if encoded.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal exceeds its limit",
        ));
    }
    Ok(encoded)
}

fn decode(encoded: &[u8]) -> StoreResult<PairedIdentity> {
    if encoded.len() > MAX_JOURNAL_BYTES || !encoded.starts_with(JOURNAL_MAGIC) {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal header is invalid",
        ));
    }
    let (wire, trailing) =
        postcard::take_from_bytes::<PairedIdentityWire>(&encoded[JOURNAL_MAGIC.len()..])
            .map_err(|_| StoreError::IdentityInitCorrupt("paired identity decoding failed"))?;
    if wire.version != 1 || !trailing.is_empty() {
        return Err(StoreError::IdentityInitCorrupt(
            "paired identity journal fields are invalid",
        ));
    }
    PairedIdentity::new(
        VaultRecord::decode(&wire.device_vault).map_err(StoreError::VaultCodec)?,
        wire.device_id,
        wire.device_generation,
        wire.iroh_endpoint_id,
    )
}

fn remove_stale_temp(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_TEMP_FILE);
    match fs::remove_file(&path) {
        Ok(()) => sync_parent(data_dir)
            .map_err(|source| super::identity_io("remove paired temp", &path, source)),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(super::identity_io("remove paired temp", &path, source)),
    }
}

fn remove_journal(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    fs::remove_file(&path)
        .map_err(|source| super::identity_io("remove paired journal", &path, source))?;
    sync_parent(data_dir)
        .map_err(|source| super::identity_io("sync paired identity directory", data_dir, source))
}

#[derive(Serialize, Deserialize)]
struct PairedIdentityWire {
    version: u16,
    device_vault: Vec<u8>,
    device_id: DeviceId,
    device_generation: u32,
    iroh_endpoint_id: IrohEndpointId,
}
