use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::GovernanceEnvelope,
    manifest::DeviceManifest,
    wire::GovernanceActionKind,
};
use hub_crypto::{UnlockThrottle, VaultRecord, VaultRecordKind};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};
use serde::{Deserialize, Serialize};

use crate::{
    GovernanceManifestCommitError, GovernanceStoreError, ManifestStoreError, Store, StoreError,
    StoreResult, VaultKey,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

pub(crate) mod marker;
mod paired;
pub(crate) mod pairing_attempt;

pub use marker::{LocalIdentity, LocalIdentityKind};
pub use paired::PairedIdentity;
pub use pairing_attempt::{
    PairingAttemptRecoverySnapshot, PairingAttemptSnapshot, PairingPublicationPermit,
};

const JOURNAL_FILE: &str = "identity-init.pending";
const JOURNAL_TEMP_FILE: &str = "identity-init.pending.tmp";
const JOURNAL_MAGIC: &[u8; 8] = b"HUBINIT\0";
/// bound: object -- the size of one item; nothing accumulates.
const MAX_VAULT_RECORD_BYTES: usize = 16 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_AUTHORIZATION_BYTES: usize = 32 * 1024;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_JOURNAL_BYTES: usize = 72 * 1024;

#[derive(Clone, Debug)]
pub struct InitialIdentity {
    root_vault: VaultRecord,
    device_vault: VaultRecord,
    authorization: GovernanceEnvelope,
}

impl InitialIdentity {
    pub fn new(
        root_vault: VaultRecord,
        device_vault: VaultRecord,
        authorization: GovernanceEnvelope,
    ) -> StoreResult<Self> {
        let value = Self {
            root_vault,
            device_vault,
            authorization,
        };
        PreparedIdentity::new(&value)?;
        Ok(value)
    }
}

impl Store {
    pub fn install_initial_identity(
        &self,
        identity: &InitialIdentity,
    ) -> StoreResult<DeviceManifest> {
        self.install_initial_identity_inner(identity, false)
    }

    pub fn install_initial_identity_with_backup(
        &self,
        identity: &InitialIdentity,
    ) -> StoreResult<DeviceManifest> {
        self.install_initial_identity_inner(identity, true)
    }

    fn install_initial_identity_inner(
        &self,
        identity: &InitialIdentity,
        backup_pending: bool,
    ) -> StoreResult<DeviceManifest> {
        let prepared = PreparedIdentity::new(identity)?;
        let account_id = identity.authorization.unsigned.id_body.account_id;
        let _backup_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if pairing_attempt::load(self)?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if self.pending_account_restore()?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if backup_pending {
            crate::account_backup::ensure_bound(self, account_id)?;
        } else {
            crate::account_backup::ensure_absent(self)?;
        }
        let journal_path = self.data_dir().join(JOURNAL_FILE);
        if marker::load(self)?.is_some()
            || (!journal_path.exists()
                && (self.vault().has_any_records()? || durable_identity_exists(self, identity)?))
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let encoded = encode_journal(identity)?;
        stage_journal(self.data_dir(), &encoded)?;
        recover_pending(self)?;
        Ok(prepared.manifest.manifest().clone())
    }

    pub fn local_identity(&self) -> StoreResult<Option<LocalIdentity>> {
        marker::load_and_audit(self)
    }

    pub fn owns_initial_identity_vaults(&self, identity: &InitialIdentity) -> StoreResult<bool> {
        if let Some(encoded) = read_optional(&self.data_dir().join(JOURNAL_FILE))? {
            let staged = decode_journal(&encoded)?;
            return Ok(same_initial_vaults(&staged, identity));
        }
        Ok(self.vault().contains_exact(&identity.root_vault)?
            || self.vault().contains_exact(&identity.device_vault)?)
    }
}

fn same_initial_vaults(left: &InitialIdentity, right: &InitialIdentity) -> bool {
    match (
        left.root_vault.encode(),
        right.root_vault.encode(),
        left.device_vault.encode(),
        right.device_vault.encode(),
    ) {
        (Ok(left_root), Ok(right_root), Ok(left_device), Ok(right_device)) => {
            left_root == right_root && left_device == right_device
        }
        _ => false,
    }
}

pub(crate) fn recover_pending(store: &Store) -> StoreResult<()> {
    pairing_attempt::recover_startup(store)?;
    remove_stale_temp(store.data_dir())?;
    let path = store.data_dir().join(JOURNAL_FILE);
    let encoded = match read_optional(&path)? {
        Some(encoded) => encoded,
        None => return paired::recover_pending(store),
    };
    let identity = decode_journal(&encoded)?;
    let prepared = PreparedIdentity::new(&identity)?;
    ensure_vault(store, &identity.root_vault)?;
    ensure_vault(store, &identity.device_vault)?;
    ensure_authority(store, &identity.authorization, &prepared.manifest)?;
    let local = LocalIdentity::from_initial_authority(
        &identity.authorization,
        prepared.manifest.manifest(),
    )?;
    crate::mailbox::initial_setup::record(
        store,
        &local,
        identity.authorization.unsigned.governance_op_id,
    )?;
    marker::ensure(store, &local)?;
    remove_journal(store.data_dir())?;
    paired::recover_pending(store)
}

pub(crate) fn has_pending_install(store: &Store) -> StoreResult<bool> {
    Ok(
        read_optional(&store.data_dir().join(JOURNAL_FILE))?.is_some()
            || paired::has_pending(store)?
            || pairing_attempt::load(store)?.is_some()
            || store
                .pending_account_restore()?
                .is_some_and(|status| status.phase != crate::AccountRestoreJournalPhase::Ready),
    )
}

pub(crate) fn current_identity_marker(store: &Store) -> StoreResult<Option<LocalIdentity>> {
    marker::load(store)
}

fn stage_journal(data_dir: &Path, encoded: &[u8]) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    if let Some(existing) = read_optional(&path)? {
        if existing == encoded {
            return Ok(());
        }
        return Err(StoreError::IdentityInitConflict);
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
        .map_err(|source| identity_io("create", &temp, source))?;
    file.write_all(&seal_identity_file(data_dir, JOURNAL_FILE, encoded)?)
        .map_err(|source| identity_io("write", &temp, source))?;
    file.sync_all()
        .map_err(|source| identity_io("sync", &temp, source))?;
    move_file(&temp, &path, MoveFileMode::PublishNew)
        .map_err(|source| identity_io("publish", &path, source))?;
    sync_parent(data_dir).map_err(|source| identity_io("sync directory", data_dir, source))
}

fn durable_identity_exists(store: &Store, identity: &InitialIdentity) -> StoreResult<bool> {
    for record in [&identity.root_vault, &identity.device_vault] {
        let key = VaultKey::new(record.account_id(), record.kind());
        match store.vault().load(key) {
            Ok(_) => return Ok(true),
            Err(StoreError::VaultNotFound) => {}
            Err(error) => return Err(error),
        }
    }
    store
        .governance()
        .frontier(identity.authorization.unsigned.id_body.account_id)
        .map(|frontier| !frontier.is_empty())
        .map_err(map_governance_error)
}

pub(crate) fn ensure_vault(store: &Store, record: &VaultRecord) -> StoreResult<()> {
    let key = VaultKey::new(record.account_id(), record.kind());
    match store.vault().load(key) {
        Ok(existing) => {
            if existing.revision() != 1
                || existing.throttle() != UnlockThrottle::default()
                || existing.record().encode().map_err(StoreError::VaultCodec)?
                    != record.encode().map_err(StoreError::VaultCodec)?
            {
                return Err(StoreError::IdentityInitConflict);
            }
            Ok(())
        }
        Err(StoreError::VaultNotFound) => store
            .vault()
            .create(record, UnlockThrottle::default())
            .map(drop),
        Err(error) => Err(error),
    }
}

fn ensure_authority(
    store: &Store,
    authorization: &GovernanceEnvelope,
    manifest: &ValidatedManifest,
) -> StoreResult<()> {
    let account_id = authorization.unsigned.id_body.account_id;
    let operation_id = authorization.unsigned.governance_op_id;
    let expected_frontier = vec![operation_id];
    let current = store
        .governance()
        .frontier(account_id)
        .map_err(map_governance_error)?;
    if current.is_empty() {
        return store
            .append_governance_with_manifest(authorization, &[], manifest)
            .map(drop)
            .map_err(map_commit_error);
    }
    if current != expected_frontier
        || store
            .governance()
            .get(account_id, operation_id)
            .map_err(map_governance_error)?
            != Some(authorization.clone())
        || store
            .manifests()
            .get_trusted(account_id, manifest.manifest().manifest_id)
            .map_err(map_manifest_error)?
            != Some(manifest.manifest().clone())
    {
        return Err(StoreError::IdentityInitConflict);
    }
    Ok(())
}

fn map_commit_error(error: GovernanceManifestCommitError) -> StoreError {
    match error {
        GovernanceManifestCommitError::Store(error) => error,
        GovernanceManifestCommitError::Governance(error) => map_governance_error(error),
        GovernanceManifestCommitError::Manifest(error) => map_manifest_error(error),
        GovernanceManifestCommitError::PairingWriter(error) => match *error {
            crate::PairingBootstrapStoreError::Store(error) => error,
            _ => StoreError::IdentityInitConflict,
        },
        GovernanceManifestCommitError::AuthorityMismatch => {
            StoreError::IdentityInitCorrupt("authorization and manifest frontier differ")
        }
        GovernanceManifestCommitError::InvalidFreezePublication
        | GovernanceManifestCommitError::StaleRevokeAccountEvidence
        | GovernanceManifestCommitError::InvalidRevokeAccountEvidence
        | GovernanceManifestCommitError::RevokeAccountEvidence(_)
        | GovernanceManifestCommitError::Relationship(_) => {
            StoreError::IdentityInitCorrupt("initial identity commit used relationship freeze data")
        }
    }
}

fn map_governance_error(error: GovernanceStoreError) -> StoreError {
    match error {
        GovernanceStoreError::Store(error) => error,
        GovernanceStoreError::Canonical(hub_core::codec::CanonicalWireError::Unknown(part)) => {
            StoreError::UnknownBody(part)
        }
        GovernanceStoreError::RoomFreezePublicationUnavailable => {
            StoreError::IdentityInitCorrupt("initial identity used room freeze data")
        }
        _ => StoreError::Corrupt("initial identity governance state is invalid"),
    }
}

fn map_manifest_error(error: ManifestStoreError) -> StoreError {
    match error {
        ManifestStoreError::Store(error) => error,
        ManifestStoreError::Canonical(hub_core::codec::CanonicalWireError::Unknown(part)) => {
            StoreError::UnknownBody(part)
        }
        _ => StoreError::Corrupt("initial identity manifest state is invalid"),
    }
}

/// Keeps unsupported canonical journal children distinct from damaged identity data.
fn canonical_identity_error(
    error: hub_core::codec::CanonicalWireError,
    damaged: &'static str,
) -> StoreError {
    match error {
        hub_core::codec::CanonicalWireError::Unknown(part) => StoreError::UnknownBody(part),
        _ => StoreError::IdentityInitCorrupt(damaged),
    }
}

struct PreparedIdentity {
    manifest: ValidatedManifest,
}

impl PreparedIdentity {
    fn new(identity: &InitialIdentity) -> StoreResult<Self> {
        encode_canonical_body(&identity.authorization)
            .map_err(|error| canonical_identity_error(error, "initial authorization is invalid"))?;
        let account_id = identity.authorization.unsigned.id_body.account_id;
        if identity.root_vault.kind() != VaultRecordKind::Root
            || identity.device_vault.kind() != VaultRecordKind::Device
            || identity.root_vault.account_id() != account_id
            || identity.device_vault.account_id() != account_id
            || identity.authorization.unsigned.id_body.action_kind
                != GovernanceActionKind::AUTHORIZE
            || !identity.authorization.unsigned.id_body.parents.is_empty()
            || identity.authorization.unsigned.id_body.logical_height != 0
        {
            return Err(StoreError::IdentityInitCorrupt(
                "initial records do not describe one root authorization",
            ));
        }
        let operations = std::slice::from_ref(&identity.authorization);
        let governance = validate_complete_governance(account_id, operations).map_err(|_| {
            StoreError::IdentityInitCorrupt("initial authorization is not complete governance")
        })?;
        if governance.reduction().accepted.len() != 1 || !governance.reduction().rejected.is_empty()
        {
            return Err(StoreError::IdentityInitCorrupt(
                "initial authorization was not accepted exactly once",
            ));
        }
        let manifest = governance
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("initial manifest is unavailable"))?
            .manifest()
            .clone();
        if manifest.id_body.active_devices.len() != 1 {
            return Err(StoreError::IdentityInitCorrupt(
                "initial manifest must contain one active device",
            ));
        }
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("initial manifest did not validate"))?;
        let manifest = catalog.validated_manifest(manifest.manifest_id).ok_or(
            StoreError::IdentityInitCorrupt("initial manifest did not enter the trusted catalog"),
        )?;
        Ok(Self { manifest })
    }
}

#[derive(Serialize, Deserialize)]
struct JournalWire {
    version: u16,
    root_vault: Vec<u8>,
    device_vault: Vec<u8>,
    authorization: Vec<u8>,
}

fn encode_journal(identity: &InitialIdentity) -> StoreResult<Vec<u8>> {
    let wire = JournalWire {
        version: 1,
        root_vault: identity
            .root_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        device_vault: identity
            .device_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        authorization: encode_canonical_body(&identity.authorization)
            .map_err(|_| StoreError::IdentityInitCorrupt("authorization encoding failed"))?,
    };
    validate_wire(&wire)?;
    let body = postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("journal encoding failed"))?;
    let mut encoded = Vec::with_capacity(JOURNAL_MAGIC.len() + body.len());
    encoded.extend_from_slice(JOURNAL_MAGIC);
    encoded.extend_from_slice(&body);
    if encoded.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt("journal exceeds its limit"));
    }
    Ok(encoded)
}

fn decode_journal(encoded: &[u8]) -> StoreResult<InitialIdentity> {
    if encoded.len() > MAX_JOURNAL_BYTES || !encoded.starts_with(JOURNAL_MAGIC) {
        return Err(StoreError::IdentityInitCorrupt("invalid journal header"));
    }
    let body = &encoded[JOURNAL_MAGIC.len()..];
    let (wire, trailing) = postcard::take_from_bytes::<JournalWire>(body)
        .map_err(|_| StoreError::IdentityInitCorrupt("journal decoding failed"))?;
    if wire.version > 1 {
        return Err(StoreError::NeedsNewerApp("the initial identity journal"));
    }
    if !trailing.is_empty() {
        return Err(StoreError::IdentityInitCorrupt(
            "journal has trailing bytes",
        ));
    }
    validate_wire(&wire)?;
    if postcard::to_allocvec(&wire)
        .map_err(|_| StoreError::IdentityInitCorrupt("journal encoding failed"))?
        != body
    {
        return Err(StoreError::IdentityInitCorrupt("journal is not canonical"));
    }
    let root_vault = VaultRecord::decode(&wire.root_vault).map_err(StoreError::VaultCodec)?;
    let device_vault = VaultRecord::decode(&wire.device_vault).map_err(StoreError::VaultCodec)?;
    let authorization = decode_canonical_body(&wire.authorization)
        .map_err(|error| canonical_identity_error(error, "authorization decoding failed"))?;
    InitialIdentity::new(root_vault, device_vault, authorization)
}

fn validate_wire(wire: &JournalWire) -> StoreResult<()> {
    if wire.version != 1
        || wire.root_vault.len() > MAX_VAULT_RECORD_BYTES
        || wire.device_vault.len() > MAX_VAULT_RECORD_BYTES
        || wire.authorization.len() > MAX_AUTHORIZATION_BYTES
    {
        return Err(StoreError::IdentityInitCorrupt(
            "journal fields exceed their limits",
        ));
    }
    Ok(())
}

fn read_optional(path: &Path) -> StoreResult<Option<Vec<u8>>> {
    read_optional_with_limit(path, MAX_JOURNAL_BYTES)
}

/// What sealing adds to an identity file: the layout tag, the nonce and the tag.
const SEALING_BYTES: usize = 4 + 24 + 16;

/// The purpose an identity file at `path` is sealed for: its final name (a staged `.tmp` copy
/// carries the name it is published under).
fn identity_purpose(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    name.strip_suffix(".tmp").unwrap_or(name).to_owned()
}

/// `plaintext` sealed as the identity file `name` of `data_dir` (ADR 0067: the folder's
/// document key; these files name the account, its device and its endpoint).
fn seal_identity_file(data_dir: &Path, name: &str, plaintext: &[u8]) -> StoreResult<Vec<u8>> {
    crate::data_key::for_data_dir(data_dir)?
        .sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .seal(name, plaintext, &mut hub_crypto::OsEntropy)
        .map_err(|_| StoreError::IdentityInitCorrupt("an identity file could not be sealed"))
}

/// The opened contents of the sealed identity file at `path`, at most `maximum` bytes.
fn read_optional_with_limit(path: &Path, maximum: usize) -> StoreResult<Option<Vec<u8>>> {
    let Some(sealed) = read_sealed_optional(path, maximum + SEALING_BYTES)? else {
        return Ok(None);
    };
    let data_dir = path.parent().unwrap_or(Path::new("."));
    let opened = crate::data_key::for_data_dir(data_dir)?
        .sealed_files(hub_crypto::DataPurpose::JsonDocs)
        .open(&identity_purpose(path), &sealed)
        .map_err(|_| StoreError::IdentityInitCorrupt("an identity file does not open"))?;
    if opened.len() > maximum {
        return Err(StoreError::IdentityInitCorrupt("journal exceeds its limit"));
    }
    Ok(Some(opened.to_vec()))
}

fn read_sealed_optional(path: &Path, maximum: usize) -> StoreResult<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(identity_io("open", path, source)),
    };
    let length = file
        .metadata()
        .map_err(|source| identity_io("metadata", path, source))?
        .len();
    if length > maximum as u64 {
        return Err(StoreError::IdentityInitCorrupt("journal exceeds its limit"));
    }
    let mut encoded = Vec::with_capacity(length as usize);
    file.take(maximum as u64 + 1)
        .read_to_end(&mut encoded)
        .map_err(|source| identity_io("read", path, source))?;
    if encoded.len() > maximum {
        return Err(StoreError::IdentityInitCorrupt("journal exceeds its limit"));
    }
    Ok(Some(encoded))
}

fn remove_journal(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_FILE);
    fs::remove_file(&path).map_err(|source| identity_io("remove", &path, source))?;
    sync_parent(data_dir).map_err(|source| identity_io("sync directory", data_dir, source))
}

fn remove_stale_temp(data_dir: &Path) -> StoreResult<()> {
    let path = data_dir.join(JOURNAL_TEMP_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {
            sync_parent(data_dir).map_err(|source| identity_io("sync directory", data_dir, source))
        }
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(identity_io("remove stale temp", &path, source)),
    }
}

fn identity_io(operation: &'static str, path: &Path, source: std::io::Error) -> StoreError {
    StoreError::IdentityInitIo {
        operation,
        path: PathBuf::from(path),
        source,
    }
}

#[cfg(test)]
mod tests;

/// Test-only: the opened bytes of the sealed identity file at `path`.
#[cfg(any(test, feature = "test-support"))]
pub fn read_identity_file_for_test(path: &Path) -> Vec<u8> {
    read_optional_with_limit(path, 1 << 20).unwrap().unwrap()
}

/// Test-only: writes `plaintext` sealed as the identity file at `path`.
#[cfg(any(test, feature = "test-support"))]
pub fn write_identity_file_for_test(path: &Path, plaintext: &[u8]) {
    let data_dir = path.parent().unwrap();
    let sealed = seal_identity_file(data_dir, &identity_purpose(path), plaintext).unwrap();
    std::fs::write(path, sealed).unwrap();
}
