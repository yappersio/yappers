//! Durable ownership of one local pairing attempt; accepted account evidence is not reset.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    sync::Arc,
};

use hub_core::{bounded::BoundedBytes, ids::PairingSessionId};
use redb::{ReadableDatabase, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use super::{PairedIdentity, marker, paired};
use crate::{
    Store, StoreError, StoreResult,
    durable_fs::{MoveFileMode, move_file, sync_parent},
};

const FILE: &str = "pairing-attempt.current";
const TEMP: &str = "pairing-attempt.current.tmp";
/// bound: object -- the size of one item; nothing accumulates.
pub(super) const MAX_BYTES: usize = paired::MAX_JOURNAL_BYTES + 64;

fn read_optional(path: &std::path::Path) -> StoreResult<Option<Vec<u8>>> {
    super::read_optional_with_limit(path, MAX_BYTES)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingAttemptSnapshot {
    pub session_id: PairingSessionId,
    pub authorization_bound: bool,
    pub discarding: bool,
}

/// Validated material for recovery UI; it does not expose vault contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingAttemptRecoverySnapshot {
    pub session_id: PairingSessionId,
    pub account_id: Option<hub_core::ids::AccountId>,
    pub stage: Option<crate::PairingBootstrapStage>,
    pub resumable: bool,
    pub discarding: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Attempt {
    version: u16,
    session_id: PairingSessionId,
    discarding: bool,
    identity: Option<BoundedBytes<{ paired::MAX_JOURNAL_BYTES }>>,
}

/// Held by the actual credential-publication task, not its cancellable caller.
pub struct PairingPublicationPermit {
    store: Arc<Store>,
    session_id: PairingSessionId,
}

impl Drop for PairingPublicationPermit {
    fn drop(&mut self) {
        let _identity = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.store
            .pairing_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.session_id);
    }
}

impl Store {
    pub fn begin_pairing_attempt(&self, session_id: PairingSessionId) -> StoreResult<()> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.pending_account_restore()?.is_some()
            || session_id.as_bytes().iter().all(|byte| *byte == 0)
            || marker::load(self)?.is_some()
            || self.data_dir().join(super::JOURNAL_FILE).exists()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        crate::account_backup::ensure_absent(self)?;
        if let Some(current) = load(self)? {
            return if current.session_id == session_id && !current.discarding {
                Ok(())
            } else {
                Err(StoreError::IdentityInitConflict)
            };
        }
        if paired::has_pending(self)? || self.vault().has_any_records()? {
            return Err(StoreError::IdentityInitConflict);
        }
        save(
            self,
            &Attempt {
                version: 1,
                session_id,
                discarding: false,
                identity: None,
            },
            true,
        )
    }

    pub fn current_pairing_attempt(&self) -> StoreResult<Option<PairingAttemptSnapshot>> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(load(self)?.map(|value| PairingAttemptSnapshot {
            session_id: value.session_id,
            authorization_bound: value.identity.is_some(),
            discarding: value.discarding,
        }))
    }

    pub fn pairing_attempt_recovery_snapshot(
        &self,
    ) -> StoreResult<Option<PairingAttemptRecoverySnapshot>> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if marker::load(self)?.is_some() {
            marker::audit(self)?;
            return Ok(None);
        }
        let Some(current) = load(self)? else {
            return Ok(None);
        };
        check_attempt_temp(self, &current)?;
        if self.data_dir().join(super::JOURNAL_FILE).exists() {
            return Err(StoreError::IdentityInitConflict);
        }
        crate::account_backup::ensure_absent(self)?;
        let identity = current
            .identity
            .as_ref()
            .map(|bytes| paired::decode(bytes.as_slice()))
            .transpose()?;
        let journal = read_optional(&self.data_dir().join("paired-identity.pending"))?;
        let temp = read_optional(&self.data_dir().join("paired-identity.pending.tmp"))?;
        let mut snapshot = PairingAttemptRecoverySnapshot {
            session_id: current.session_id,
            account_id: None,
            stage: None,
            resumable: false,
            discarding: current.discarding,
        };
        if let Some(identity) = identity {
            let encoded = paired::encode(&identity)?;
            if journal.as_ref().is_some_and(|bytes| bytes != &encoded)
                || temp.as_ref().is_some_and(|bytes| bytes != &encoded)
            {
                return Err(StoreError::IdentityInitConflict);
            }
            let main_vault = self
                .vault()
                .pairing_recovery_material(Some(identity.device_vault()))?;
            self.pairing_bootstraps().check_pending_discard(&identity)?;
            snapshot.account_id = Some(identity.account_id());
            snapshot.stage = self
                .pairing_bootstraps()
                .get(identity.account_id())
                .map_err(|_| StoreError::IdentityInitCorrupt("invalid pairing recovery bootstrap"))?
                .map(|bootstrap| bootstrap.stage);
            snapshot.resumable = !current.discarding && journal.is_some() && main_vault;
        } else {
            if journal.is_some() || temp.is_some() {
                return Err(StoreError::IdentityInitConflict);
            }
            self.vault().pairing_recovery_material(None)?;
            let read = self.database().begin_read()?;
            if read.open_table(crate::schema::PAIRING_BOOTSTRAPS)?.len()? != 0
                || read.open_table(crate::schema::PAIRING_CATCH_UP)?.len()? != 0
            {
                return Err(StoreError::IdentityInitConflict);
            }
        }
        Ok(Some(snapshot))
    }

    pub fn bind_pairing_attempt(&self, identity: &PairedIdentity) -> StoreResult<()> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut current = require_active(self, identity.transcript().offer.session_id)?;
        let encoded = paired::encode(identity)?;
        if let Some(bound) = &current.identity {
            return if bound.as_slice() == encoded {
                Ok(())
            } else {
                Err(StoreError::IdentityInitConflict)
            };
        }
        if marker::load(self)?.is_some()
            || paired::has_pending(self)?
            || self.vault().has_any_records()?
        {
            return Err(StoreError::IdentityInitConflict);
        }
        current.identity = Some(
            BoundedBytes::new(encoded)
                .map_err(|_| StoreError::IdentityInitCorrupt("pairing binding exceeds limit"))?,
        );
        save(self, &current, false)
    }

    pub fn bound_pairing_identity(
        &self,
        session_id: PairingSessionId,
    ) -> StoreResult<Option<PairedIdentity>> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = require_active(self, session_id)?;
        current
            .identity
            .as_ref()
            .map(|bytes| paired::decode(bytes.as_slice()))
            .transpose()
    }

    pub fn begin_pairing_publication(
        self: &Arc<Self>,
        session_id: PairingSessionId,
    ) -> StoreResult<PairingPublicationPermit> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if require_active(self, session_id)?.identity.is_none() {
            return Err(StoreError::IdentityInitConflict);
        }
        if !self
            .pairing_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id)
        {
            return Err(StoreError::IdentityInitConflict);
        }
        Ok(PairingPublicationPermit {
            store: Arc::clone(self),
            session_id,
        })
    }

    pub fn request_pairing_discard(&self, session_id: PairingSessionId) -> StoreResult<()> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut current = load(self)?.ok_or(StoreError::IdentityInitConflict)?;
        if current.session_id != session_id || marker::load(self)?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        current.discarding = true;
        save(self, &current, false)
    }

    /// Refresh owns only an unbound attempt; authorization and refresh race under one lock.
    pub fn discard_unbound_pairing(&self, session_id: PairingSessionId) -> StoreResult<bool> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(mut current) = load(self)? else {
            return Ok(false);
        };
        if current.session_id != session_id
            || current.identity.is_some()
            || current.discarding
            || marker::load(self)?.is_some()
        {
            return Ok(false);
        }
        current.discarding = true;
        save(self, &current, false)?;
        Ok(true)
    }

    pub async fn finish_pairing_discard(&self, session_id: PairingSessionId) -> StoreResult<()> {
        let identity = {
            let _guard = self
                .account_backup_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            discard_identity(self, session_id)?
        };
        if let Some(identity) = &identity {
            identity
                .device_vault()
                .discard_device_platform_user_credential(
                    identity.account_id(),
                    identity.device_id(),
                    identity.device_generation(),
                )
                .await
                .map_err(StoreError::VaultCodec)?;
        }
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = discard_identity(self, session_id)?;
        if let Some(identity) = &current {
            self.pairing_bootstraps()
                .discard_pending_attempt(identity)?;
            self.vault()
                .remove_exact_pairing_device(identity.device_vault())?;
            remove_optional(self, "paired-identity.pending")?;
            remove_optional(self, "paired-identity.pending.tmp")?;
        }
        clear_attempt_files(self, session_id)
    }
}

fn discard_identity(
    store: &Store,
    session_id: PairingSessionId,
) -> StoreResult<Option<PairedIdentity>> {
    let current = load(store)?.ok_or(StoreError::IdentityInitConflict)?;
    if current.session_id != session_id
        || !current.discarding
        || marker::load(store)?.is_some()
        || store
            .pairing_publications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&session_id)
    {
        return Err(StoreError::IdentityInitConflict);
    }
    check_attempt_temp(store, &current)?;
    let identity = current
        .identity
        .as_ref()
        .map(|bytes| paired::decode(bytes.as_slice()))
        .transpose()?;
    if let Some(identity) = &identity {
        for file in ["paired-identity.pending", "paired-identity.pending.tmp"] {
            if let Some(journal) = read_optional(&store.data_dir().join(file))?
                && journal != paired::encode(identity)?
            {
                return Err(StoreError::IdentityInitConflict);
            }
        }
        store
            .vault()
            .check_exact_pairing_device(identity.device_vault())?;
        store.pairing_bootstraps().check_pending_discard(identity)?;
    } else if paired::has_pending(store)? || store.vault().has_any_records()? {
        return Err(StoreError::IdentityInitConflict);
    }
    Ok(identity)
}

pub(crate) fn require_active(store: &Store, session_id: PairingSessionId) -> StoreResult<Attempt> {
    let current = load(store)?.ok_or(StoreError::IdentityInitConflict)?;
    if current.session_id != session_id || current.discarding {
        return Err(StoreError::IdentityInitConflict);
    }
    Ok(current)
}

pub(crate) fn require_bound(store: &Store, identity: &PairedIdentity) -> StoreResult<()> {
    let current = require_active(store, identity.transcript().offer.session_id)?;
    if current.identity.as_ref().map(|bytes| bytes.as_slice())
        != Some(paired::encode(identity)?.as_slice())
    {
        return Err(StoreError::IdentityInitConflict);
    }
    Ok(())
}

pub(super) fn is_discarding(store: &Store) -> StoreResult<bool> {
    Ok(load(store)?.is_some_and(|current| current.discarding))
}

pub(super) fn clear_activated(store: &Store, identity: &PairedIdentity) -> StoreResult<()> {
    require_bound(store, identity)?;
    clear_attempt_files(store, identity.transcript().offer.session_id)
}

pub(super) fn recover_startup(store: &Store) -> StoreResult<()> {
    recover_attempt_temp(store)?;
    let Some(current) = load(store)? else {
        return Ok(());
    };
    if let Some(active) = marker::load(store)? {
        marker::audit(store)?;
        let Some(bound) = current.identity else {
            return Err(StoreError::IdentityInitConflict);
        };
        let paired = paired::decode(bound.as_slice())?;
        if active.account_id() == paired.account_id()
            && active.device_id() == paired.device_id()
            && active.device_generation() == paired.device_generation()
        {
            if let Some(journal) = read_optional(&store.data_dir().join("paired-identity.pending"))?
                && journal != paired::encode(&paired)?
            {
                return Err(StoreError::IdentityInitConflict);
            }
            remove_optional(store, "paired-identity.pending")?;
            return clear_attempt_files(store, current.session_id);
        }
        return Err(StoreError::IdentityInitConflict);
    }
    if current.identity.is_none()
        && !paired::has_pending(store)?
        && !store.vault().has_any_records()?
    {
        return clear_attempt_files(store, current.session_id);
    }
    // Bound missing-journal and Discarding records remain explicitly recoverable/discardable.
    Ok(())
}

pub(crate) fn load(store: &Store) -> StoreResult<Option<Attempt>> {
    let Some(bytes) = read_optional(&store.data_dir().join(FILE))? else {
        return Ok(None);
    };
    decode_attempt(&bytes).map(Some)
}

fn decode_attempt(bytes: &[u8]) -> StoreResult<Attempt> {
    if bytes.len() > MAX_BYTES {
        return Err(StoreError::IdentityInitCorrupt(
            "pairing attempt exceeds limit",
        ));
    }
    let value: Attempt = postcard::from_bytes(bytes)
        .map_err(|_| StoreError::IdentityInitCorrupt("invalid pairing attempt"))?;
    if value.version > 1 {
        return Err(StoreError::NeedsNewerApp("a pairing attempt journal"));
    }
    if value.version != 1
        || value.session_id.as_bytes().iter().all(|byte| *byte == 0)
        || postcard::to_allocvec(&value)
            .map_err(|_| StoreError::IdentityInitCorrupt("invalid pairing attempt"))?
            != bytes
    {
        return Err(StoreError::IdentityInitCorrupt(
            "noncanonical pairing attempt",
        ));
    }
    if let Some(bound) = &value.identity
        && paired::decode(bound.as_slice())?
            .transcript()
            .offer
            .session_id
            != value.session_id
    {
        return Err(StoreError::IdentityInitCorrupt(
            "pairing attempt binding mismatch",
        ));
    }
    Ok(value)
}

fn clear_attempt_files(store: &Store, session_id: PairingSessionId) -> StoreResult<()> {
    let current = load(store)?.ok_or(StoreError::IdentityInitConflict)?;
    if current.session_id != session_id {
        return Err(StoreError::IdentityInitConflict);
    }
    check_attempt_temp(store, &current)?;
    // A failed TEMP cleanup must leave the published fence in place.
    remove_optional(store, TEMP)?;
    remove_optional(store, FILE)
}

/// What [`TEMP`] holds.
enum AttemptTemp {
    Absent,
    /// It does not decode: [`save`] writes TEMP, syncs it and only then
    /// renames it, so this is a write that never finished (a crash between
    /// creating and syncing it, or a write that failed), never published
    /// and safe to drop. SW-15: it must not keep the store from opening.
    Unfinished,
    Written(Attempt),
}

fn read_attempt_temp(store: &Store) -> StoreResult<AttemptTemp> {
    let bytes = match read_optional(&store.data_dir().join(TEMP)) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(AttemptTemp::Absent),
        // Larger than any attempt `save` writes.
        Err(StoreError::IdentityInitCorrupt(_)) => return Ok(AttemptTemp::Unfinished),
        Err(error) => return Err(error),
    };
    Ok(decode_attempt(&bytes).map_or(AttemptTemp::Unfinished, AttemptTemp::Written))
}

fn check_attempt_temp(store: &Store, expected: &Attempt) -> StoreResult<()> {
    if let AttemptTemp::Written(temp) = read_attempt_temp(store)?
        && (temp.session_id != expected.session_id
            || (temp.identity.is_some() && temp.identity != expected.identity))
    {
        return Err(StoreError::IdentityInitConflict);
    }
    Ok(())
}

fn recover_attempt_temp(store: &Store) -> StoreResult<()> {
    let temp_path = store.data_dir().join(TEMP);
    let temp = match read_attempt_temp(store)? {
        AttemptTemp::Absent => return Ok(()),
        AttemptTemp::Unfinished => return remove_optional(store, TEMP),
        AttemptTemp::Written(temp) => temp,
    };
    let current = load(store)?;
    let promote = match &current {
        None => {
            if temp.identity.is_none()
                && (paired::has_pending(store)? || store.vault().has_any_records()?)
            {
                return Err(StoreError::IdentityInitConflict);
            }
            temp.identity.is_some()
        }
        Some(current) => {
            if current.session_id != temp.session_id
                || (current.identity.is_some() && temp.identity.is_none() && temp.discarding)
                || (current.identity.is_some()
                    && temp.identity.is_some()
                    && current.identity != temp.identity)
                || (current.discarding
                    && current.identity.is_none()
                    && temp.identity.is_some()
                    && !temp.discarding)
            {
                return Err(StoreError::IdentityInitConflict);
            }
            (current.identity.is_none() && temp.identity.is_some())
                || (!current.discarding && temp.discarding)
        }
    };
    if promote {
        move_file(
            &temp_path,
            &store.data_dir().join(FILE),
            if current.is_some() {
                MoveFileMode::ReplaceExisting
            } else {
                MoveFileMode::PublishNew
            },
        )
        .map_err(|error| super::identity_io("recover pairing attempt temp", &temp_path, error))?;
        sync_parent(store.data_dir()).map_err(|error| {
            super::identity_io("sync recovered pairing attempt", store.data_dir(), error)
        })
    } else {
        remove_optional(store, TEMP)
    }
}

fn save(store: &Store, value: &Attempt, new: bool) -> StoreResult<()> {
    let bytes = postcard::to_allocvec(value)
        .map_err(|_| StoreError::IdentityInitCorrupt("pairing attempt encoding failed"))?;
    if bytes.len() > MAX_BYTES {
        return Err(StoreError::IdentityInitCorrupt(
            "pairing attempt exceeds limit",
        ));
    }
    let temp = store.data_dir().join(TEMP);
    check_attempt_temp(store, value)?;
    remove_optional(store, TEMP)?;
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|error| super::identity_io("create pairing attempt", &temp, error))?;
    file.write_all(&super::seal_identity_file(store.data_dir(), FILE, &bytes)?)
        .and_then(|_| file.sync_all())
        .map_err(|error| super::identity_io("write pairing attempt", &temp, error))?;
    drop(file);
    move_file(
        &temp,
        &store.data_dir().join(FILE),
        if new {
            MoveFileMode::PublishNew
        } else {
            MoveFileMode::ReplaceExisting
        },
    )
    .map_err(|error| super::identity_io("publish pairing attempt", &temp, error))?;
    sync_parent(store.data_dir())
        .map_err(|error| super::identity_io("sync pairing attempt", store.data_dir(), error))
}

fn remove_optional(store: &Store, name: &str) -> StoreResult<()> {
    let path = store.data_dir().join(name);
    match fs::remove_file(&path) {
        Ok(()) => sync_parent(store.data_dir())
            .map_err(|error| super::identity_io("sync pairing removal", store.data_dir(), error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(super::identity_io("remove pairing attempt", &path, error)),
    }
}

#[cfg(all(test, windows))]
mod refresh_tests {
    use super::super::tests::paired_attempt;
    use super::*;

    #[test]
    fn guarded_refresh_cannot_discard_authorization_or_another_session() {
        for winner in [0, 1, 2] {
            let directory = tempfile::tempdir().unwrap();
            let store = Arc::new(Store::open(Some(directory.path())).unwrap());
            let identity = paired_attempt(190);
            let session = identity.transcript().offer.session_id;
            store.begin_pairing_attempt(session).unwrap();
            assert!(
                !store
                    .discard_unbound_pairing(PairingSessionId::from_bytes([191; 16]))
                    .unwrap()
            );
            let barrier = std::sync::Barrier::new(2);
            let (bound, discarded) = match winner {
                0 => (
                    store.bind_pairing_attempt(&identity).is_ok(),
                    store.discard_unbound_pairing(session).unwrap(),
                ),
                1 => {
                    let discarded = store.discard_unbound_pairing(session).unwrap();
                    (store.bind_pairing_attempt(&identity).is_ok(), discarded)
                }
                _ => std::thread::scope(|scope| {
                    let bind = scope.spawn(|| {
                        barrier.wait();
                        store.bind_pairing_attempt(&identity).is_ok()
                    });
                    let discard = scope.spawn(|| {
                        barrier.wait();
                        store.discard_unbound_pairing(session).unwrap()
                    });
                    (bind.join().unwrap(), discard.join().unwrap())
                }),
            };
            assert_ne!(bound, discarded);
            let current = store.current_pairing_attempt().unwrap().unwrap();
            assert_eq!(current.authorization_bound, bound);
            assert_eq!(current.discarding, discarded);
            assert!(!store.discard_unbound_pairing(session).unwrap());
            if bound {
                assert!(store.bound_pairing_identity(session).unwrap().is_some());
            }
        }
    }
}
