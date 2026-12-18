//! P-ACCOUNT-BACKUP: durable own-account version bookkeeping only.
//!
//! No snapshot is accepted, exported, decrypted or installed here. Observing a
//! valid root-signed envelope records a rollback floor; it does not validate its
//! payload schema or relationship carry. Export/adoption integration must check
//! current local account/device authority and the complete typed snapshot first.
//! This is independent of account_backup.rs's mnemonic-confirmation marker.
use hub_core::{
    account_backup::AccountBackupVersion,
    ids::{AccountId, DeviceId, GovernanceOpId},
};
use hub_crypto::account_backup::VerifiedAccountBackup;
use redb::{ReadableDatabase, ReadableTable};

use crate::{LocalIdentity, Store, StoreError, schema};

// Independent of the window lifetime. Never infer this counter from a reservation
// or a signed copy merely encountered during recovery.
pub(crate) fn local_seal_key(identity: LocalIdentity) -> Vec<u8> {
    [
        b"local-seal/1/".as_slice(),
        identity.account_id().as_bytes(),
        identity.device_id().as_bytes(),
        &identity.device_generation().to_be_bytes(),
    ]
    .concat()
}

fn local_seal(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    identity: LocalIdentity,
    state: OwnAccountBackupVersionState,
) -> Result<Option<AccountBackupVersion>, OwnAccountBackupVersionError> {
    let Some(row) = table.get(local_seal_key(identity).as_slice())? else {
        return Ok(None);
    };
    let counter = u64::from_be_bytes(
        row.value()
            .try_into()
            .map_err(|_| OwnAccountBackupVersionError::Corrupt)?,
    );
    if counter == 0
        || state
            .signed_floor
            .is_none_or(|floor| floor.version.counter < counter)
    {
        return Err(OwnAccountBackupVersionError::Corrupt);
    }
    Ok(Some(AccountBackupVersion {
        counter,
        author_device_id: identity.device_id(),
    }))
}

fn checked_local_seal(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    identity: LocalIdentity,
    state: OwnAccountBackupVersionState,
) -> Result<Option<AccountBackupVersion>, OwnAccountBackupVersionError> {
    match local_seal(table, identity, state) {
        Err(OwnAccountBackupVersionError::Corrupt) => {
            crate::restore_backup_search::isolate(table, &local_seal_key(identity))?;
            Ok(None)
        }
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OwnAccountBackupSignedFloor {
    pub version: AccountBackupVersion,
    pub ciphertext_hash: [u8; 32],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnAccountBackupVersionState {
    /// Includes burnt reservations: a failed export never reuses its counter.
    pub reserved_counter: u64,
    /// Highest cryptographically verified observation, independent of unfinished
    /// local reservations. An unfinished higher counter is not a signed backup.
    pub signed_floor: Option<OwnAccountBackupSignedFloor>,
    /// The newest backup this device's state is built on: one it adopted (installed) or
    /// sealed itself. A copy merely offered during a restore never raises it. A new backup
    /// names it as `based_on`, so a holder never takes a copy that skipped it (#58/#59).
    pub adopted_floor: Option<AccountBackupVersion>,
}

impl OwnAccountBackupVersionState {
    /// RT-12: the newest backup version of the account this device knows: the higher of its
    /// signed floor and the version its state builds on.
    #[must_use]
    pub fn newest_known(&self) -> Option<AccountBackupVersion> {
        self.signed_floor
            .map(|floor| floor.version)
            .max(self.adopted_floor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnAccountBackupObserveOutcome {
    Advanced,
    AlreadyKnown,
}

#[derive(Debug, thiserror::Error)]
pub enum OwnAccountBackupVersionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("account backup version row is corrupt")]
    Corrupt,
    #[error("account backup file promotion failed")]
    Promotion(#[from] std::io::Error),
    #[error("account backup snapshot evidence changed")]
    StaleSnapshot,
    #[error("account backup counter is exhausted")]
    Exhausted,
    #[error("account backup owner does not match")]
    OwnerMismatch,
    #[error("account backup version is below the signed floor")]
    Rollback,
    #[error("account backup version has conflicting ciphertext hashes")]
    Conflict,
}

store_error_from_redb!(OwnAccountBackupVersionError);

/// Private Store capture of exact installed identity, verified active authority and
/// evidence revision. Never reconstructed from webview metadata or a backup payload.
#[derive(Clone, Debug)]
pub struct OwnAccountBackupExportBinding {
    identity: LocalIdentity,
    evidence_revision: u64,
    governance_frontier: Vec<GovernanceOpId>,
}
impl OwnAccountBackupExportBinding {
    pub fn identity(&self) -> LocalIdentity {
        self.identity
    }
    pub fn evidence_revision(&self) -> u64 {
        self.evidence_revision
    }
}

/// Promotion-only token made from exact Crypto-verified bytes before staging.
/// It carries no snapshot authority, keys or permission to adopt data.
pub struct OwnAccountBackupPreparedPromotion {
    binding: OwnAccountBackupExportBinding,
    floor: OwnAccountBackupSignedFloor,
    partial: bool,
}

pub struct OwnAccountBackupVersionRepository<'store> {
    store: &'store Store,
}

impl Store {
    pub fn own_account_backup_versions(&self) -> OwnAccountBackupVersionRepository<'_> {
        OwnAccountBackupVersionRepository { store: self }
    }
}

impl OwnAccountBackupVersionRepository<'_> {
    pub fn state(
        &self,
        owner: AccountId,
    ) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
        read_state(&table, owner)
    }

    /// Capture/read/verify without a writer. Identity installation is excluded by
    /// backup_guard only while the inputs are read; the owned governance capture is
    /// validated after the guard is released. Every later writer compares all inputs.
    pub fn prepare_export_binding(
        &self,
        expected: LocalIdentity,
    ) -> Result<OwnAccountBackupExportBinding, OwnAccountBackupVersionError> {
        let (revision, governance) = {
            let _identity_guard = self
                .store
                .account_backup_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if crate::identity_init::current_identity_marker(self.store)? != Some(expected) {
                return Err(OwnAccountBackupVersionError::StaleSnapshot);
            }
            let read = self.store.database().begin_read()?;
            let revision = crate::account_evidence::revision_in_read(&read, expected.account_id())?;
            let governance = crate::governance::snapshot_in_read(&read, expected.account_id())
                .map_err(|_| OwnAccountBackupVersionError::StaleSnapshot)?;
            (revision, governance)
        };
        let complete = hub_viewbase::validate_complete_governance(
            expected.account_id(),
            &governance.operations,
        )
        .map_err(|_| OwnAccountBackupVersionError::StaleSnapshot)?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| OwnAccountBackupVersionError::StaleSnapshot)?;
        if complete.reduction().governance_heads.as_slice() != governance.frontier
            || !authority
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|device| {
                    device.device_id == expected.device_id()
                        && device.device_generation == expected.device_generation()
                })
        {
            return Err(OwnAccountBackupVersionError::StaleSnapshot);
        }
        Ok(OwnAccountBackupExportBinding {
            identity: expected,
            evidence_revision: revision,
            governance_frontier: governance.frontier,
        })
    }
    /// Reserves the next counter, at least `min_counter`. A fresh start passes the wall clock
    /// in milliseconds: it must replace an earlier copy a friend holds, whose counter this
    /// device may never have seen, and every counter a backup chain reaches stays far below a
    /// millisecond timestamp (HUNT-recovery-1 exit).
    pub fn reserve_export(
        &self,
        binding: &OwnAccountBackupExportBinding,
        min_counter: u64,
    ) -> Result<AccountBackupVersion, OwnAccountBackupVersionError> {
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let write = crate::durable_write(&self.store.database())?;
        require_export_binding(self.store, &write, binding)?;
        let version = reserve_in_write(
            &write,
            binding.identity.account_id(),
            binding.identity.device_id(),
            min_counter,
        )?;
        write.commit()?;
        Ok(version)
    }

    /// Commits before returning a usable version. Does not sign, grant device
    /// authority, mutate account evidence, or replace the previous export blob.
    pub fn reserve(
        &self,
        owner: AccountId,
        author_device_id: DeviceId,
    ) -> Result<AccountBackupVersion, OwnAccountBackupVersionError> {
        let write = crate::durable_write(&self.store.database())?;
        let version = reserve_in_write(&write, owner, author_device_id, 0)?;
        write.commit()?;
        Ok(version)
    }

    /// Accepts only Crypto's sealed verification token for exact admitted signed
    /// bytes. Recording this floor alone NEVER means the snapshot was adopted.
    /// Lower versions and equal-version/different-hash observations do not write.
    pub fn observe_signed_floor(
        &self,
        owner: AccountId,
        verified: &VerifiedAccountBackup<'_>,
    ) -> Result<OwnAccountBackupObserveOutcome, OwnAccountBackupVersionError> {
        self.observe_signed_floor_inner(owner, verified, None)
    }

    /// Start empty can continue this device's own branch without claiming it
    /// has installed an independent copy. An adoption or explicit Skip takes priority.
    pub fn export_predecessor(
        &self,
        identity: LocalIdentity,
        skipped: bool,
    ) -> Result<Option<AccountBackupVersion>, OwnAccountBackupVersionError> {
        let read = self.store.database().begin_read()?;
        let state = read_state(
            &read.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?,
            identity.account_id(),
        )?;
        if state.adopted_floor.is_some()
            || skipped
            || identity.kind() != crate::LocalIdentityKind::Restored
        {
            return Ok(state.adopted_floor);
        }
        match local_seal(
            &read.open_table(schema::RESTORE_BACKUP_SEARCH)?,
            identity,
            state,
        ) {
            Err(OwnAccountBackupVersionError::Corrupt) => {}
            result => return result,
        }
        drop(read);
        // Re-read both rows under the writer. A concurrent successful seal
        // must never be archived on the strength of an older read.
        let write = crate::durable_write(&self.store.database())?;
        let state = read_state(
            &write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?,
            identity.account_id(),
        )?;
        let predecessor = match state.adopted_floor {
            Some(version) => Some(version),
            None => checked_local_seal(
                &mut write.open_table(schema::RESTORE_BACKUP_SEARCH)?,
                identity,
                state,
            )?,
        };
        write.commit()?;
        Ok(predecessor)
    }

    /// Commit the complete seal and its predecessor bookkeeping atomically.
    pub fn observe_export_signed_floor(
        &self,
        binding: &OwnAccountBackupExportBinding,
        verified: &VerifiedAccountBackup<'_>,
    ) -> Result<OwnAccountBackupObserveOutcome, OwnAccountBackupVersionError> {
        self.observe_signed_floor_inner(binding.identity.account_id(), verified, Some(binding))
    }

    /// Explicit partial files consume their reservation but never become a recovery
    /// advertisement, even when the file is successfully published.
    pub fn prepare_partial_export_promotion(
        &self,
        binding: &OwnAccountBackupExportBinding,
        verified: &VerifiedAccountBackup<'_>,
    ) -> Result<OwnAccountBackupPreparedPromotion, OwnAccountBackupVersionError> {
        let mut prepared = self.prepare_export_promotion(binding, verified)?;
        prepared.partial = true;
        Ok(prepared)
    }

    /// Records that this device's state now builds on `version`: an adoption installed it, or
    /// this device sealed it. Never lowers the floor.
    pub fn observe_adopted(
        &self,
        owner: AccountId,
        version: AccountBackupVersion,
    ) -> Result<(), OwnAccountBackupVersionError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
            let mut state = read_state(&table, owner)?;
            if state
                .adopted_floor
                .is_some_and(|adopted| adopted >= version)
            {
                return Ok(());
            }
            state.adopted_floor = Some(version);
            state.reserved_counter = state.reserved_counter.max(version.counter);
            table.insert(owner.as_bytes().as_slice(), encode_state(state).as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Records the exact verified file identity off the writer. The final promotion
    /// still checks installed identity, authority, evidence and the highest signed floor.
    pub fn prepare_export_promotion(
        &self,
        binding: &OwnAccountBackupExportBinding,
        verified: &VerifiedAccountBackup<'_>,
    ) -> Result<OwnAccountBackupPreparedPromotion, OwnAccountBackupVersionError> {
        let unsigned = &verified.envelope().unsigned;
        if unsigned.metadata.owner != binding.identity.account_id() {
            return Err(OwnAccountBackupVersionError::OwnerMismatch);
        }
        Ok(OwnAccountBackupPreparedPromotion {
            binding: binding.clone(),
            partial: false,
            floor: OwnAccountBackupSignedFloor {
                version: unsigned.metadata.backup_version,
                ciphertext_hash: unsigned.ciphertext_hash,
            },
        })
    }

    /// [`Self::prepare_export_promotion`] then [`Self::promote_prepared_export`].
    pub fn promote_current_export<T>(
        &self,
        binding: &OwnAccountBackupExportBinding,
        verified: &VerifiedAccountBackup<'_>,
        promote: impl FnOnce() -> Result<T, std::io::Error>,
    ) -> Result<T, OwnAccountBackupVersionError> {
        let prepared = self.prepare_export_promotion(binding, verified)?;
        self.promote_prepared_export(&prepared, promote)
    }

    /// Promotion check: the caller stages and syncs the bytes and verifies them off the store.
    /// No store row changes. The check reads the binding and the signed floor in a short writer
    /// it then drops, so `promote` -- the atomic filesystem move and its sync -- never runs
    /// while the store's writer is held. The backup guard, held from the check through the
    /// move, keeps identity installation and every other export promotion out meanwhile. A
    /// later evidence or floor change only finds a file that was current when it was moved,
    /// as it would had it come after the move; a crash leaves the old file or the new one.
    pub fn promote_prepared_export<T>(
        &self,
        prepared: &OwnAccountBackupPreparedPromotion,
        promote: impl FnOnce() -> Result<T, std::io::Error>,
    ) -> Result<T, OwnAccountBackupVersionError> {
        let binding = &prepared.binding;
        let owner = binding.identity.account_id();
        let _identity_guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let write = self.store.database().begin_write()?;
            require_export_binding(self.store, &write, binding)?;
            let table = write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
            let state = read_state(&table, owner)?;
            let current = if prepared.partial {
                let version = prepared.floor.version;
                version.author_device_id == binding.identity.device_id()
                    && state.reserved_counter == version.counter
                    && state.newest_known().is_none_or(|known| known < version)
            } else {
                state.signed_floor == Some(prepared.floor)
            };
            if !current {
                return Err(OwnAccountBackupVersionError::StaleSnapshot);
            }
        }
        Ok(promote()?)
    }
    fn observe_signed_floor_inner(
        &self,
        owner: AccountId,
        verified: &VerifiedAccountBackup<'_>,
        expected_binding: Option<&OwnAccountBackupExportBinding>,
    ) -> Result<OwnAccountBackupObserveOutcome, OwnAccountBackupVersionError> {
        let unsigned = &verified.envelope().unsigned;
        if unsigned.metadata.owner != owner {
            return Err(OwnAccountBackupVersionError::OwnerMismatch);
        }
        let incoming = OwnAccountBackupSignedFloor {
            version: unsigned.metadata.backup_version,
            ciphertext_hash: unsigned.ciphertext_hash,
        };
        let _identity_guard = expected_binding.map(|_| {
            self.store
                .account_backup_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
        let write = crate::durable_write(&self.store.database())?;
        if let Some(binding) = expected_binding {
            require_export_binding(self.store, &write, binding)?;
        }
        let outcome = {
            let mut table = write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
            let mut state = read_state(&table, owner)?;
            if let Some(previous) = state.signed_floor {
                if incoming.version < previous.version {
                    return Err(OwnAccountBackupVersionError::Rollback);
                }
                if incoming.version == previous.version {
                    if incoming.ciphertext_hash != previous.ciphertext_hash {
                        return Err(OwnAccountBackupVersionError::Conflict);
                    }
                    return Ok(OwnAccountBackupObserveOutcome::AlreadyKnown);
                }
            }
            if let Some(binding) = expected_binding {
                let identity = binding.identity;
                if identity.kind() == crate::LocalIdentityKind::Restored
                    && unsigned.ext.fresh_start.is_none()
                    && state.adopted_floor.is_none()
                {
                    let mut search = write.open_table(schema::RESTORE_BACKUP_SEARCH)?;
                    let previous = checked_local_seal(&mut search, identity, state)?;
                    if incoming.version.author_device_id != identity.device_id()
                        || unsigned.ext.author_device_generation
                            != Some(identity.device_generation())
                        || unsigned.ext.based_on != previous
                    {
                        return Err(OwnAccountBackupVersionError::StaleSnapshot);
                    }
                    search.insert(
                        local_seal_key(identity).as_slice(),
                        incoming.version.counter.to_be_bytes().as_slice(),
                    )?;
                } else {
                    state.adopted_floor = state.adopted_floor.max(Some(incoming.version));
                }
            }
            state.reserved_counter = state.reserved_counter.max(incoming.version.counter);
            state.signed_floor = Some(incoming);
            table.insert(owner.as_bytes().as_slice(), encode_state(state).as_slice())?;
            OwnAccountBackupObserveOutcome::Advanced
        };
        write.commit()?;
        Ok(outcome)
    }
}

fn require_export_binding(
    store: &Store,
    write: &redb::WriteTransaction,
    binding: &OwnAccountBackupExportBinding,
) -> Result<(), OwnAccountBackupVersionError> {
    if crate::identity_init::current_identity_marker(store)? != Some(binding.identity)
        || crate::account_evidence::revision_in_write(write, binding.identity.account_id())?
            != binding.evidence_revision
        || crate::governance::persisted_frontier_in_write(write, binding.identity.account_id())
            .map_err(|_| OwnAccountBackupVersionError::StaleSnapshot)?
            != binding.governance_frontier
    {
        return Err(OwnAccountBackupVersionError::StaleSnapshot);
    }
    Ok(())
}

fn reserve_in_write(
    write: &redb::WriteTransaction,
    owner: AccountId,
    author_device_id: DeviceId,
    min_counter: u64,
) -> Result<AccountBackupVersion, OwnAccountBackupVersionError> {
    let mut table = write.open_table(schema::OWN_ACCOUNT_BACKUP_VERSIONS)?;
    let mut state = read_state(&table, owner)?;
    let counter = state
        .reserved_counter
        .checked_add(1)
        .ok_or(OwnAccountBackupVersionError::Exhausted)?
        .max(min_counter);
    state.reserved_counter = counter;
    table.insert(owner.as_bytes().as_slice(), encode_state(state).as_slice())?;
    Ok(AccountBackupVersion {
        counter,
        author_device_id,
    })
}

pub(crate) fn read_state(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: AccountId,
) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
    table
        .get(owner.as_bytes().as_slice())?
        .map(|row| decode_state(row.value()))
        .transpose()
        .map(|value| value.unwrap_or_default())
}

// Exact bounded private Store encoding: u16 version=1, u64 reservation, u8 presence and
// optionally u64 counter + fixed device-id + ciphertext hash (the signed floor), then u8
// presence and optionally u64 counter + fixed device-id (the adopted floor).
fn encode_state(state: OwnAccountBackupVersionState) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(124);
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&state.reserved_counter.to_be_bytes());
    match state.signed_floor {
        None => bytes.push(0),
        Some(floor) => {
            bytes.push(1);
            bytes.extend_from_slice(&floor.version.counter.to_be_bytes());
            bytes.extend_from_slice(floor.version.author_device_id.as_bytes());
            bytes.extend_from_slice(&floor.ciphertext_hash);
        }
    }
    match state.adopted_floor {
        None => bytes.push(0),
        Some(version) => {
            bytes.push(1);
            bytes.extend_from_slice(&version.counter.to_be_bytes());
            bytes.extend_from_slice(version.author_device_id.as_bytes());
        }
    }
    bytes
}

fn decode_version(bytes: &[u8]) -> Option<AccountBackupVersion> {
    Some(AccountBackupVersion {
        counter: u64::from_be_bytes(bytes.get(..8)?.try_into().ok()?),
        author_device_id: DeviceId::from_bytes(bytes.get(8..40)?.try_into().ok()?),
    })
}

pub(crate) fn decode_state(
    bytes: &[u8],
) -> Result<OwnAccountBackupVersionState, OwnAccountBackupVersionError> {
    let bad = || OwnAccountBackupVersionError::Corrupt;
    if bytes.len() < 12 || bytes[..2] != 1u16.to_be_bytes() {
        return Err(bad());
    }
    let reserved_counter = u64::from_be_bytes(bytes[2..10].try_into().map_err(|_| bad())?);
    let (signed_floor, rest) = match bytes[10] {
        0 => (None, &bytes[11..]),
        1 if bytes.len() >= 84 => {
            let version = decode_version(&bytes[11..51]).ok_or_else(bad)?;
            if version.counter > reserved_counter {
                return Err(bad());
            }
            (
                Some(OwnAccountBackupSignedFloor {
                    version,
                    ciphertext_hash: bytes[51..83].try_into().map_err(|_| bad())?,
                }),
                &bytes[83..],
            )
        }
        _ => return Err(bad()),
    };
    let adopted_floor = match rest {
        [0] => None,
        [1, version @ ..] if version.len() == 40 => {
            let version = decode_version(version).ok_or_else(bad)?;
            if version.counter > reserved_counter {
                return Err(bad());
            }
            Some(version)
        }
        _ => return Err(bad()),
    };
    Ok(OwnAccountBackupVersionState {
        reserved_counter,
        signed_floor,
        adopted_floor,
    })
}

#[cfg(test)]
mod tests;

/// Existing platform durable_fs path: Windows uses MOVEFILE_WRITE_THROUGH |
/// MOVEFILE_REPLACE_EXISTING; Unix syncs the destination parent after rename.
/// false means promotion succeeded but the directory durability check failed.
pub fn durable_account_export_replace(
    from: &std::path::Path,
    to: &std::path::Path,
) -> Result<bool, std::io::Error> {
    crate::durable_fs::move_file(from, to, crate::durable_fs::MoveFileMode::ReplaceExisting)?;
    let parent = to
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    Ok(crate::durable_fs::sync_parent(parent).is_ok())
}

/// Publishes a partial backup only to an unused path, consuming the staged file.
pub fn durable_account_export_publish_new(
    from: tempfile::TempPath,
    to: &std::path::Path,
) -> Result<bool, std::io::Error> {
    #[cfg(windows)]
    {
        crate::durable_fs::move_file(&from, to, crate::durable_fs::MoveFileMode::PublishNew)?;
    }
    #[cfg(not(windows))]
    {
        // Prefer the platform's exclusive rename, including volumes without hard links.
        from.persist_noclobber(to).map_err(|err| err.error)?;
    }
    let parent = to
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    Ok(crate::durable_fs::sync_parent(parent).is_ok())
}
