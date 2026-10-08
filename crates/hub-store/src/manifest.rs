//! Bounded trusted-manifest persistence and isolated candidate quarantine.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, ManifestId},
    limits::DEVICE_MANIFEST_BODY_BYTES,
    manifest::DeviceManifest,
};
use hub_viewbase::ValidatedManifest;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

mod candidate_state;
mod state;

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
pub const MAX_MANIFESTS_PER_ACCOUNT: usize = 4_096;
pub const MAX_MANIFEST_BYTES_PER_ACCOUNT: usize = 64 * 1024 * 1024;
pub const MAX_MANIFEST_CANDIDATES_PER_ACCOUNT: usize = 512;
pub const MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT: usize = 16 * 1024 * 1024;
pub const MAX_MANIFEST_PAGE_RECORDS: usize = 256;
const MAX_MANIFEST_PAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TRUSTED_MANIFEST_RECORD_BYTES: usize = VALUE_HEADER_BYTES + DEVICE_MANIFEST_BODY_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestPutOutcome {
    Inserted,
    AlreadyPresent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestPage {
    pub manifests: Vec<DeviceManifest>,
    pub next_manifest_id: Option<ManifestId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrustedManifestUsageSnapshot {
    pub records: usize,
    pub stored_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManifestCandidateUsageSnapshot {
    pub revision: u64,
    pub records: u64,
    pub stored_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedTrustedManifestInsert {
    account_id: AccountId,
    target: state::RawGuard,
    candidate: state::RawGuard,
    candidate_global: Option<candidate_state::RawGuard>,
    account: state::RawGuard,
    global: state::RawGuard,
    outcome: ManifestPutOutcome,
    digest: [u8; 32],
}

/// Sealed point-read proof for one trusted manifest and its account aggregate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedTrustedManifestGuard {
    account_id: AccountId,
    manifest_id: ManifestId,
    key: Vec<u8>,
    manifest: Vec<u8>,
    account_state: Vec<u8>,
    digest: [u8; 32],
    _seal: TrustedManifestGuardSeal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrustedManifestGuardSeal;

impl PreparedTrustedManifestGuard {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedCandidateMutation {
    target: state::RawGuard,
    global: candidate_state::RawGuard,
    outcome: ManifestPutOutcome,
    digest: [u8; 32],
}

pub(crate) struct CheckedTrustedManifestInsert<'prepared, 'write> {
    prepared: &'prepared PreparedTrustedManifestInsert,
    _write: &'write redb::WriteTransaction,
}

impl PreparedTrustedManifestInsert {
    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Whether applying this changes no row: the manifest is already trusted and no candidate
    /// row moves.
    pub(crate) fn changes_nothing(&self) -> bool {
        self.outcome == ManifestPutOutcome::AlreadyPresent
            && self.candidate.expected == self.candidate.proposed
            && self
                .candidate_global
                .as_ref()
                .is_none_or(|guard| guard.expected == guard.proposed)
    }
}

pub struct ManifestRepository<'store> {
    store: &'store Store,
}

impl<'store> ManifestRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn put_trusted(
        &self,
        validated: &ValidatedManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared = prepare_trusted_in_read(&read, validated)?;
        drop(read);
        // A manifest already trusted needs no durable commit (A-16): session handshakes put the
        // same manifests again and again.
        if prepared.changes_nothing() {
            return Ok(ManifestPutOutcome::AlreadyPresent);
        }
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let outcome = apply_prepared_trusted_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn put_candidate(
        &self,
        manifest: &DeviceManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared = prepare_candidate_insert_in_read(&read, manifest)?;
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let outcome = apply_prepared_candidate_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn promote_candidate(
        &self,
        validated: &ValidatedManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared = prepare_candidate_promotion_in_read(&read, validated)?;
        drop(read);

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        let outcome = apply_prepared_trusted_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn trusted_usage(
        &self,
        account_id: AccountId,
    ) -> Result<TrustedManifestUsageSnapshot, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let trusted = read
            .open_table(schema::MANIFESTS)
            .map_err(StoreError::from)?;
        let usage = scan_account_usage(&trusted, account_id, StorageClass::Trusted)?;
        Ok(TrustedManifestUsageSnapshot {
            records: usage.records,
            stored_bytes: usage.stored_bytes,
        })
    }

    pub fn candidate_usage(&self) -> Result<ManifestCandidateUsageSnapshot, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let state = read
            .open_table(schema::MANIFEST_CANDIDATE_STATE)
            .map_err(StoreError::from)?;
        let (_, usage) = candidate_state::read_guard(&state)?;
        Ok(ManifestCandidateUsageSnapshot {
            revision: usage.revision,
            records: usage.records,
            stored_bytes: usage.stored_bytes,
        })
    }

    #[cfg(test)]
    fn put_into(
        &self,
        definition: redb::TableDefinition<&'static [u8], &'static [u8]>,
        class: StorageClass,
        manifest: &DeviceManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        manifest
            .validate_integrity()
            .map_err(|_| ManifestStoreError::InvalidManifest)?;
        let canonical = encode_canonical_body(manifest)?;
        let encoded = encode_value(&canonical)?;
        let account_id = manifest.id_body.account_id;
        let manifest_id = manifest.manifest_id;
        let key = manifest_key(account_id, manifest_id);

        if class == StorageClass::Trusted {
            let read = self
                .store
                .database()
                .begin_read()
                .map_err(StoreError::from)?;
            let prepared = prepare_trusted_from_tables(
                &read
                    .open_table(schema::MANIFESTS)
                    .map_err(StoreError::from)?,
                &read
                    .open_table(schema::MANIFEST_CANDIDATES)
                    .map_err(StoreError::from)?,
                &read
                    .open_table(schema::MANIFEST_STATE)
                    .map_err(StoreError::from)?,
                &read
                    .open_table(schema::MANIFEST_CANDIDATE_STATE)
                    .map_err(StoreError::from)?,
                manifest,
                false,
            )?;
            drop(read);
            let mut write = self
                .store
                .database()
                .begin_write()
                .map_err(StoreError::from)?;
            write
                .set_durability(redb::Durability::Immediate)
                .map_err(StoreError::from)?;
            write.set_two_phase_commit(true);
            write.set_quick_repair(true);
            let outcome = apply_prepared_trusted_in_write(&write, &prepared)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(outcome);
        }

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);

        {
            let mut table = write.open_table(definition).map_err(StoreError::from)?;
            let usage = scan_account_usage(&table, account_id, class)?;
            if let Some(existing) = table.get(key.as_slice()).map_err(StoreError::from)? {
                let existing = existing.value();
                decode_value(existing, account_id, manifest_id)?;
                if existing == encoded.as_slice() {
                    return Ok(ManifestPutOutcome::AlreadyPresent);
                }
                return Err(ManifestStoreError::ManifestCollision);
            }

            validate_insert_usage(class, usage, encoded.len())?;
            table
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(ManifestPutOutcome::Inserted)
    }

    pub fn get_trusted(
        &self,
        account_id: AccountId,
        manifest_id: ManifestId,
    ) -> Result<Option<DeviceManifest>, ManifestStoreError> {
        self.get_from(schema::MANIFESTS, account_id, manifest_id)
    }

    pub fn get(
        &self,
        account_id: AccountId,
        manifest_id: ManifestId,
    ) -> Result<Option<DeviceManifest>, ManifestStoreError> {
        self.get_trusted(account_id, manifest_id)
    }

    pub fn get_candidate(
        &self,
        account_id: AccountId,
        manifest_id: ManifestId,
    ) -> Result<Option<DeviceManifest>, ManifestStoreError> {
        self.get_from(schema::MANIFEST_CANDIDATES, account_id, manifest_id)
    }

    fn get_from(
        &self,
        definition: redb::TableDefinition<&'static [u8], &'static [u8]>,
        account_id: AccountId,
        manifest_id: ManifestId,
    ) -> Result<Option<DeviceManifest>, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read.open_table(definition).map_err(StoreError::from)?;
        let key = manifest_key(account_id, manifest_id);
        let encoded = bounded_manifest_value(&table, key.as_slice())?;
        encoded
            .as_deref()
            .map(|bytes| decode_value(bytes, account_id, manifest_id))
            .transpose()
    }

    pub fn remove_candidate(
        &self,
        account_id: AccountId,
        manifest_id: ManifestId,
    ) -> Result<bool, ManifestStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let Some(prepared) = prepare_candidate_remove_in_read(&read, account_id, manifest_id)?
        else {
            return Ok(false);
        };
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        apply_prepared_candidate_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(true)
    }

    pub fn list_trusted_page(
        &self,
        account_id: AccountId,
        after_manifest_id: Option<ManifestId>,
        max_records: usize,
    ) -> Result<ManifestPage, ManifestStoreError> {
        self.list_from(
            schema::MANIFESTS,
            account_id,
            after_manifest_id,
            max_records,
        )
    }

    pub fn list_page(
        &self,
        account_id: AccountId,
        after_manifest_id: Option<ManifestId>,
        max_records: usize,
    ) -> Result<ManifestPage, ManifestStoreError> {
        self.list_trusted_page(account_id, after_manifest_id, max_records)
    }

    pub fn list_candidate_page(
        &self,
        account_id: AccountId,
        after_manifest_id: Option<ManifestId>,
        max_records: usize,
    ) -> Result<ManifestPage, ManifestStoreError> {
        self.list_from(
            schema::MANIFEST_CANDIDATES,
            account_id,
            after_manifest_id,
            max_records,
        )
    }

    fn list_from(
        &self,
        definition: redb::TableDefinition<&'static [u8], &'static [u8]>,
        account_id: AccountId,
        after_manifest_id: Option<ManifestId>,
        max_records: usize,
    ) -> Result<ManifestPage, ManifestStoreError> {
        validate_page_size(max_records)?;

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read.open_table(definition).map_err(StoreError::from)?;
        let range_start = manifest_key(
            account_id,
            after_manifest_id.unwrap_or_else(|| ManifestId::from_bytes([0; 32])),
        );
        let range_end = manifest_key(account_id, ManifestId::from_bytes([0xff; 32]));
        let range = table
            .range(range_start.as_slice()..=range_end.as_slice())
            .map_err(StoreError::from)?;
        let mut manifests = Vec::with_capacity(max_records);
        let mut loaded_bytes = 0_usize;
        let mut has_more = false;

        for entry in range {
            let (key, value) = entry.map_err(StoreError::from)?;
            let manifest_id = manifest_id_from_key(key.value(), account_id)?;
            if after_manifest_id == Some(manifest_id) {
                continue;
            }
            if manifests.len() == max_records {
                has_more = true;
                break;
            }
            validate_encoded_layout(value.value())?;
            let Some(next_loaded_bytes) = loaded_bytes.checked_add(value.value().len()) else {
                return Err(ManifestStoreError::Corrupt(
                    "manifest page byte usage overflow",
                ));
            };
            if next_loaded_bytes > MAX_MANIFEST_PAGE_BYTES {
                has_more = true;
                break;
            }
            loaded_bytes = next_loaded_bytes;
            manifests.push(decode_value(value.value(), account_id, manifest_id)?);
        }

        Ok(ManifestPage {
            next_manifest_id: has_more.then(|| {
                manifests
                    .last()
                    .expect("non-empty bounded manifest page")
                    .manifest_id
            }),
            manifests,
        })
    }
}

fn prepare_candidate_insert_in_read(
    read: &redb::ReadTransaction,
    manifest: &DeviceManifest,
) -> Result<PreparedCandidateMutation, ManifestStoreError> {
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::InvalidManifest)?;
    let encoded = encode_value(&encode_canonical_body(manifest)?)?;
    let account_id = manifest.id_body.account_id;
    let manifest_id = manifest.manifest_id;
    let key = manifest_key(account_id, manifest_id);
    let candidates = read
        .open_table(schema::MANIFEST_CANDIDATES)
        .map_err(StoreError::from)?;
    let existing = bounded_manifest_value(&candidates, key.as_slice())?;
    let outcome = if let Some(existing) = existing.as_deref() {
        decode_value(existing, account_id, manifest_id)?;
        if existing != encoded.as_slice() {
            return Err(ManifestStoreError::ManifestCollision);
        }
        ManifestPutOutcome::AlreadyPresent
    } else {
        ManifestPutOutcome::Inserted
    };
    let states = read
        .open_table(schema::MANIFEST_CANDIDATE_STATE)
        .map_err(StoreError::from)?;
    let (mut global, usage) = candidate_state::read_guard(&states)?;
    if existing.is_some() && usage.records == 0 {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state is inconsistent",
        ));
    }
    if outcome == ManifestPutOutcome::Inserted {
        validate_insert_usage(
            StorageClass::Candidate,
            scan_account_usage(&candidates, account_id, StorageClass::Candidate)?,
            encoded.len(),
        )?;
        global.proposed = Some(candidate_state::encode(usage.inserted(encoded.len())?));
    }
    let mut prepared = PreparedCandidateMutation {
        target: state::RawGuard {
            key,
            expected: existing,
            proposed: Some(encoded),
        },
        global,
        outcome,
        digest: [0; 32],
    };
    prepared.digest = prepared_candidate_digest(&prepared)?;
    Ok(prepared)
}

fn prepare_candidate_remove_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<Option<PreparedCandidateMutation>, ManifestStoreError> {
    let key = manifest_key(account_id, manifest_id);
    let candidates = read
        .open_table(schema::MANIFEST_CANDIDATES)
        .map_err(StoreError::from)?;
    let Some(existing) = bounded_manifest_value(&candidates, key.as_slice())? else {
        return Ok(None);
    };
    decode_value(&existing, account_id, manifest_id)?;
    let states = read
        .open_table(schema::MANIFEST_CANDIDATE_STATE)
        .map_err(StoreError::from)?;
    let (mut global, usage) = candidate_state::read_guard(&states)?;
    if usage.records == 0 {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state is inconsistent",
        ));
    }
    global.proposed = Some(candidate_state::encode(usage.removed(existing.len())?));
    let mut prepared = PreparedCandidateMutation {
        target: state::RawGuard {
            key,
            expected: Some(existing),
            proposed: None,
        },
        global,
        outcome: ManifestPutOutcome::Inserted,
        digest: [0; 32],
    };
    prepared.digest = prepared_candidate_digest(&prepared)?;
    Ok(Some(prepared))
}

fn apply_prepared_candidate_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedCandidateMutation,
) -> Result<ManifestPutOutcome, ManifestStoreError> {
    if prepared_candidate_digest(prepared)? != prepared.digest {
        return Err(ManifestStoreError::Corrupt(
            "prepared manifest candidate digest is invalid",
        ));
    }
    check_raw_guard(write, schema::MANIFEST_CANDIDATES, &prepared.target)?;
    check_candidate_state_guard(write, &prepared.global)?;
    if prepared.target.expected != prepared.target.proposed {
        apply_optional_raw_guard(write, schema::MANIFEST_CANDIDATES, &prepared.target)?;
        apply_candidate_state_guard(write, &prepared.global)?;
    }
    Ok(prepared.outcome)
}

fn check_candidate_state_guard(
    write: &redb::WriteTransaction,
    guard: &candidate_state::RawGuard,
) -> Result<(), ManifestStoreError> {
    let table = write
        .open_table(schema::MANIFEST_CANDIDATE_STATE)
        .map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let current = table
        .get(candidate_state::GLOBAL_KEY)
        .map_err(StoreError::from)?;
    if current.as_ref().map(|value| value.value()) != guard.expected.as_deref() {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn apply_candidate_state_guard(
    write: &redb::WriteTransaction,
    guard: &candidate_state::RawGuard,
) -> Result<(), ManifestStoreError> {
    let value = guard
        .proposed
        .as_deref()
        .ok_or(ManifestStoreError::Corrupt(
            "prepared manifest candidate state is absent",
        ))?;
    write
        .open_table(schema::MANIFEST_CANDIDATE_STATE)
        .map_err(StoreError::from)?
        .insert(candidate_state::GLOBAL_KEY, value)
        .map_err(StoreError::from)?;
    Ok(())
}

fn prepared_candidate_digest(
    prepared: &PreparedCandidateMutation,
) -> Result<[u8; 32], ManifestStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-manifest-candidate.v1");
    digest_manifest_part(&mut hasher, &prepared.target.key)?;
    digest_manifest_optional(&mut hasher, prepared.target.expected.as_deref())?;
    digest_manifest_optional(&mut hasher, prepared.target.proposed.as_deref())?;
    digest_manifest_optional(&mut hasher, prepared.global.expected.as_deref())?;
    digest_manifest_optional(&mut hasher, prepared.global.proposed.as_deref())?;
    hasher.update(&[match prepared.outcome {
        ManifestPutOutcome::Inserted => 1,
        ManifestPutOutcome::AlreadyPresent => 0,
    }]);
    Ok(*hasher.finalize().as_bytes())
}

pub(crate) fn prepare_trusted_in_read(
    read: &redb::ReadTransaction,
    validated: &ValidatedManifest,
) -> Result<PreparedTrustedManifestInsert, ManifestStoreError> {
    prepare_trusted_from_tables(
        &read
            .open_table(schema::MANIFESTS)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_CANDIDATES)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_STATE)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_CANDIDATE_STATE)
            .map_err(StoreError::from)?,
        validated.manifest(),
        false,
    )
}

pub(crate) fn prepare_trusted_in_write(
    write: &redb::WriteTransaction,
    validated: &ValidatedManifest,
) -> Result<PreparedTrustedManifestInsert, ManifestStoreError> {
    prepare_trusted_from_tables(
        &write
            .open_table(schema::MANIFESTS)
            .map_err(StoreError::from)?,
        &write
            .open_table(schema::MANIFEST_CANDIDATES)
            .map_err(StoreError::from)?,
        &write
            .open_table(schema::MANIFEST_STATE)
            .map_err(StoreError::from)?,
        &write
            .open_table(schema::MANIFEST_CANDIDATE_STATE)
            .map_err(StoreError::from)?,
        validated.manifest(),
        false,
    )
}

fn prepare_candidate_promotion_in_read(
    read: &redb::ReadTransaction,
    validated: &ValidatedManifest,
) -> Result<PreparedTrustedManifestInsert, ManifestStoreError> {
    prepare_trusted_from_tables(
        &read
            .open_table(schema::MANIFESTS)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_CANDIDATES)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_STATE)
            .map_err(StoreError::from)?,
        &read
            .open_table(schema::MANIFEST_CANDIDATE_STATE)
            .map_err(StoreError::from)?,
        validated.manifest(),
        true,
    )
}

fn prepare_trusted_from_tables<M, C, S, CS>(
    manifests: &M,
    candidates: &C,
    states: &S,
    candidate_states: &CS,
    manifest: &DeviceManifest,
    remove_candidate: bool,
) -> Result<PreparedTrustedManifestInsert, ManifestStoreError>
where
    M: ReadableTable<&'static [u8], &'static [u8]>,
    C: ReadableTable<&'static [u8], &'static [u8]>,
    S: ReadableTable<&'static [u8], &'static [u8]>,
    CS: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_manifest_trust();
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::InvalidManifest)?;
    let canonical = encode_canonical_body(manifest)?;
    let encoded = encode_value(&canonical)?;
    let account_id = manifest.id_body.account_id;
    let manifest_id = manifest.manifest_id;
    let key = manifest_key(account_id, manifest_id);
    state::validate_table_shape(states)?;
    let existing = bounded_manifest_value(manifests, key.as_slice())?;
    let outcome = if let Some(existing) = existing.as_deref() {
        decode_value(existing, account_id, manifest_id)?;
        if existing != encoded.as_slice() {
            return Err(ManifestStoreError::ManifestCollision);
        }
        ManifestPutOutcome::AlreadyPresent
    } else {
        ManifestPutOutcome::Inserted
    };
    let (mut account_guard, account_state) =
        state::read_guard(states, &state::account_key(account_id))?;
    let (mut global_guard, global_state) = state::read_guard(states, state::GLOBAL_KEY)?;
    if account_state.revision > global_state.revision
        || account_state.records > global_state.records
        || account_state.stored_bytes > global_state.stored_bytes
        || existing.is_some() && (account_state.records == 0 || global_state.records == 0)
    {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state is inconsistent",
        ));
    }
    if outcome == ManifestPutOutcome::Inserted {
        let revision = global_state
            .revision
            .checked_add(1)
            .ok_or(ManifestStoreError::Corrupt(
                "trusted manifest revision exhausted",
            ))?;
        account_guard.proposed = Some(state::encode(account_state.inserted(
            revision,
            encoded.len(),
            false,
        )?));
        global_guard.proposed = Some(state::encode(global_state.inserted(
            revision,
            encoded.len(),
            true,
        )?));
    }
    let target = state::RawGuard {
        key: key.clone(),
        expected: existing.clone(),
        proposed: Some(encoded),
    };
    let candidate_expected = bounded_manifest_value(candidates, key.as_slice())?;
    if let Some(candidate) = candidate_expected.as_deref() {
        decode_value(candidate, account_id, manifest_id)?;
        if candidate != target.proposed.as_deref().expect("encoded manifest") {
            return Err(ManifestStoreError::ManifestCollision);
        }
    }
    let candidate = state::RawGuard {
        key,
        expected: candidate_expected.clone(),
        proposed: if remove_candidate {
            None
        } else {
            candidate_expected
        },
    };
    let candidate_global = if remove_candidate {
        let (mut guard, usage) = candidate_state::read_guard(candidate_states)?;
        if let Some(candidate) = candidate.expected.as_deref() {
            if usage.records == 0 {
                return Err(ManifestStoreError::Corrupt(
                    "manifest candidate state is inconsistent",
                ));
            }
            guard.proposed = Some(candidate_state::encode(usage.removed(candidate.len())?));
        }
        Some(guard)
    } else {
        None
    };
    let mut prepared = PreparedTrustedManifestInsert {
        account_id,
        target,
        candidate,
        candidate_global,
        account: account_guard,
        global: global_guard,
        outcome,
        digest: [0; 32],
    };
    prepared.digest = prepared_manifest_digest(&prepared)?;
    Ok(prepared)
}

pub(crate) fn apply_prepared_trusted_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedTrustedManifestInsert,
) -> Result<ManifestPutOutcome, ManifestStoreError> {
    let checked = check_prepared_trusted_in_write(write, prepared)?;
    apply_checked_trusted_in_write(checked)
}

pub(crate) fn check_prepared_trusted_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedTrustedManifestInsert,
) -> Result<CheckedTrustedManifestInsert<'prepared, 'write>, ManifestStoreError> {
    if prepared_manifest_digest(prepared)? != prepared.digest {
        return Err(ManifestStoreError::Corrupt(
            "prepared trusted manifest digest is invalid",
        ));
    }
    check_raw_guard(write, schema::MANIFESTS, &prepared.target)?;
    check_raw_guard(write, schema::MANIFEST_CANDIDATES, &prepared.candidate)?;
    if let Some(candidate_global) = &prepared.candidate_global {
        check_candidate_state_guard(write, candidate_global)?;
    }
    check_raw_guard(write, schema::MANIFEST_STATE, &prepared.account)?;
    check_raw_guard(write, schema::MANIFEST_STATE, &prepared.global)?;
    Ok(CheckedTrustedManifestInsert {
        prepared,
        _write: write,
    })
}

pub(crate) fn apply_checked_trusted_in_write(
    checked: CheckedTrustedManifestInsert<'_, '_>,
) -> Result<ManifestPutOutcome, ManifestStoreError> {
    let prepared = checked.prepared;
    let write = checked._write;
    if prepared.outcome == ManifestPutOutcome::Inserted {
        apply_raw_guard(write, schema::MANIFESTS, &prepared.target)?;
        apply_raw_guard(write, schema::MANIFEST_STATE, &prepared.account)?;
        apply_raw_guard(write, schema::MANIFEST_STATE, &prepared.global)?;
        // An account's trusted manifests are its own view's evidence, and a relationship
        // peer's are the evidence of every local account that reserves it.
        if crate::account_evidence::is_local_account_in_write(write, prepared.account_id)? {
            crate::account_evidence::touch_in_write(write, prepared.account_id)?;
        }
        crate::account_evidence::touch_for_peer_in_write(write, prepared.account_id)?;
    }
    if prepared.candidate.expected != prepared.candidate.proposed {
        apply_optional_raw_guard(write, schema::MANIFEST_CANDIDATES, &prepared.candidate)?;
    }
    if let Some(candidate_global) = &prepared.candidate_global
        && candidate_global.expected != candidate_global.proposed
    {
        apply_candidate_state_guard(write, candidate_global)?;
    }
    Ok(prepared.outcome)
}

fn check_raw_guard(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &state::RawGuard,
) -> Result<(), ManifestStoreError> {
    let table = write.open_table(table).map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
    if current.as_ref().map(|value| value.value()) != guard.expected.as_deref() {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn apply_raw_guard(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &state::RawGuard,
) -> Result<(), ManifestStoreError> {
    let value = guard.proposed.as_ref().ok_or(ManifestStoreError::Corrupt(
        "prepared trusted manifest value is absent",
    ))?;
    write
        .open_table(table)
        .map_err(StoreError::from)?
        .insert(guard.key.as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

fn apply_optional_raw_guard(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &state::RawGuard,
) -> Result<(), ManifestStoreError> {
    let mut table = write.open_table(table).map_err(StoreError::from)?;
    match guard.proposed.as_deref() {
        Some(value) => {
            table
                .insert(guard.key.as_slice(), value)
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(guard.key.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

fn prepared_manifest_digest(
    prepared: &PreparedTrustedManifestInsert,
) -> Result<[u8; 32], ManifestStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-trusted-manifest.v1");
    hasher.update(prepared.account_id.as_bytes());
    for guard in [
        &prepared.target,
        &prepared.candidate,
        &prepared.account,
        &prepared.global,
    ] {
        digest_manifest_part(&mut hasher, &guard.key)?;
        digest_manifest_optional(&mut hasher, guard.expected.as_deref())?;
        digest_manifest_optional(&mut hasher, guard.proposed.as_deref())?;
    }
    match &prepared.candidate_global {
        Some(guard) => {
            hasher.update(&[1]);
            digest_manifest_optional(&mut hasher, guard.expected.as_deref())?;
            digest_manifest_optional(&mut hasher, guard.proposed.as_deref())?;
        }
        None => {
            hasher.update(&[0]);
        }
    }
    hasher.update(&[match prepared.outcome {
        ManifestPutOutcome::Inserted => 1,
        ManifestPutOutcome::AlreadyPresent => 0,
    }]);
    Ok(*hasher.finalize().as_bytes())
}

fn digest_manifest_optional(
    hasher: &mut blake3::Hasher,
    value: Option<&[u8]>,
) -> Result<(), ManifestStoreError> {
    match value {
        Some(value) => {
            hasher.update(&[1]);
            digest_manifest_part(hasher, value)
        }
        None => {
            hasher.update(&[0]);
            Ok(())
        }
    }
}

fn digest_manifest_part(
    hasher: &mut blake3::Hasher,
    bytes: &[u8],
) -> Result<(), ManifestStoreError> {
    hasher.update(
        &u64::try_from(bytes.len())
            .map_err(|_| ManifestStoreError::InvalidManifest)?
            .to_be_bytes(),
    );
    hasher.update(bytes);
    Ok(())
}

pub(crate) fn trusted_snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<DeviceManifest>, ManifestStoreError> {
    let table = read
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    trusted_snapshot_from_table(&table, account_id)
}

pub(crate) fn trusted_snapshot_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Vec<DeviceManifest>, ManifestStoreError> {
    let table = write
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    trusted_snapshot_from_table(&table, account_id)
}

pub(crate) fn trusted_manifest_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<Option<DeviceManifest>, ManifestStoreError> {
    let table = read
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    trusted_manifest_from_table(&table, account_id, manifest_id)
}

pub(crate) fn prepare_trusted_manifest_guard_in_read(
    read: &redb::ReadTransaction,
    manifest: &DeviceManifest,
) -> Result<PreparedTrustedManifestGuard, ManifestStoreError> {
    let account_id = manifest.id_body.account_id;
    let manifest_id = manifest.manifest_id;
    let key = manifest_key(account_id, manifest_id);
    let manifests = read
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    let stored = manifests
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(ManifestStoreError::PreparedStateChanged)?;
    if stored.value().len() > MAX_TRUSTED_MANIFEST_RECORD_BYTES
        || decode_value(stored.value(), account_id, manifest_id)? != *manifest
    {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    let manifest_bytes = stored.value().to_vec();
    let states = read
        .open_table(schema::MANIFEST_STATE)
        .map_err(StoreError::from)?;
    let state_key = state::account_key(account_id);
    let state = states
        .get(state_key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(ManifestStoreError::PreparedStateChanged)?;
    state::decode(state.value())?;
    let account_state = state.value().to_vec();
    let mut prepared = PreparedTrustedManifestGuard {
        account_id,
        manifest_id,
        key,
        manifest: manifest_bytes,
        account_state,
        digest: [0; 32],
        _seal: TrustedManifestGuardSeal,
    };
    prepared.digest = trusted_manifest_guard_digest(&prepared);
    Ok(prepared)
}

pub(crate) fn verify_prepared_trusted_manifest_guard(
    prepared: &PreparedTrustedManifestGuard,
) -> Result<(), ManifestStoreError> {
    if prepared.key != manifest_key(prepared.account_id, prepared.manifest_id)
        || prepared.manifest.len() > MAX_TRUSTED_MANIFEST_RECORD_BYTES
        || prepared.digest != trusted_manifest_guard_digest(prepared)
    {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    let _ = decode_value(
        prepared.manifest.as_slice(),
        prepared.account_id,
        prepared.manifest_id,
    )?;
    state::decode(prepared.account_state.as_slice())?;
    Ok(())
}

/// Writer check is intentionally exact raw point reads only.
pub(crate) fn check_prepared_trusted_manifest_guard_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedTrustedManifestGuard,
) -> Result<(), ManifestStoreError> {
    let manifests = write
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if manifests
        .get(prepared.key.as_slice())
        .map_err(StoreError::from)?
        .as_ref()
        .map(|value| value.value())
        != Some(prepared.manifest.as_slice())
    {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    let states = write
        .open_table(schema::MANIFEST_STATE)
        .map_err(StoreError::from)?;
    let state_key = state::account_key(prepared.account_id);
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if states
        .get(state_key.as_slice())
        .map_err(StoreError::from)?
        .as_ref()
        .map(|value| value.value())
        != Some(prepared.account_state.as_slice())
    {
        return Err(ManifestStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn trusted_manifest_guard_digest(prepared: &PreparedTrustedManifestGuard) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-trusted-manifest-guard.v1");
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(prepared.manifest_id.as_bytes());
    digest_manifest_part(&mut hasher, &prepared.key).expect("bounded manifest guard key");
    digest_manifest_part(&mut hasher, &prepared.manifest).expect("bounded manifest guard value");
    digest_manifest_part(&mut hasher, &prepared.account_state)
        .expect("bounded manifest state guard");
    *hasher.finalize().as_bytes()
}

fn trusted_manifest_from_table<T>(
    table: &T,
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<Option<DeviceManifest>, ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let key = manifest_key(account_id, manifest_id);
    table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_value(value.value(), account_id, manifest_id))
        .transpose()
}

fn trusted_snapshot_from_table<T>(
    table: &T,
    account_id: AccountId,
) -> Result<Vec<DeviceManifest>, ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let start = manifest_key(account_id, ManifestId::from_bytes([0; 32]));
    let end = manifest_key(account_id, ManifestId::from_bytes([0xff; 32]));
    let mut manifests = Vec::new();
    let mut bytes = 0_usize;
    for entry in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let manifest_id = manifest_id_from_key(key.value(), account_id)?;
        bytes = bytes
            .checked_add(value.value().len())
            .filter(|bytes| *bytes <= MAX_MANIFEST_BYTES_PER_ACCOUNT)
            .ok_or(ManifestStoreError::ManifestByteQuotaExceeded)?;
        manifests.push(decode_value(value.value(), account_id, manifest_id)?);
        if manifests.len() > MAX_MANIFESTS_PER_ACCOUNT {
            return Err(ManifestStoreError::ManifestQuotaExceeded);
        }
    }
    Ok(manifests)
}

pub(crate) fn manifest_key(account_id: AccountId, manifest_id: ManifestId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + ManifestId::BYTE_LEN);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(manifest_id.as_bytes());
    key
}

pub(crate) fn trusted_record(
    manifest: &DeviceManifest,
) -> Result<(Vec<u8>, Vec<u8>), ManifestStoreError> {
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::InvalidManifest)?;
    let canonical = encode_canonical_body(manifest)?;
    Ok((
        manifest_key(manifest.id_body.account_id, manifest.manifest_id),
        encode_value(&canonical)?,
    ))
}

pub(crate) fn audit_trusted(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let manifests = read
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    if manifests.len().map_err(StoreError::from)? > state::MAX_TRUSTED_MANIFESTS_TOTAL {
        return Err(StoreError::Corrupt("trusted manifest row quota exceeded"));
    }
    let mut accounts = std::collections::BTreeMap::<AccountId, (u64, u64)>::new();
    let mut global_records = 0_u64;
    let mut global_bytes = 0_u64;
    for entry in manifests.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN + ManifestId::BYTE_LEN
            || value.value().len() > VALUE_HEADER_BYTES + DEVICE_MANIFEST_BODY_BYTES
        {
            return Err(StoreError::Corrupt("trusted manifest row is oversized"));
        }
        let account_id = AccountId::from_bytes(
            key.value()[..AccountId::BYTE_LEN]
                .try_into()
                .map_err(|_| StoreError::Corrupt("trusted manifest key is invalid"))?,
        );
        let manifest_id = manifest_id_from_key(key.value(), account_id)
            .map_err(|_| StoreError::Corrupt("trusted manifest key is invalid"))?;
        decode_value(value.value(), account_id, manifest_id)
            .map_err(|_| StoreError::Corrupt("trusted manifest value is invalid"))?;
        let stored_bytes = u64::try_from(value.value().len())
            .map_err(|_| StoreError::Corrupt("trusted manifest byte usage overflow"))?;
        global_records = global_records
            .checked_add(1)
            .filter(|records| *records <= state::MAX_TRUSTED_MANIFESTS_TOTAL)
            .ok_or(StoreError::Corrupt("trusted manifest row quota exceeded"))?;
        global_bytes = global_bytes
            .checked_add(stored_bytes)
            .filter(|bytes| *bytes <= state::MAX_TRUSTED_MANIFEST_BYTES_TOTAL)
            .ok_or(StoreError::Corrupt("trusted manifest byte quota exceeded"))?;
        let usage = accounts.entry(account_id).or_default();
        usage.0 = usage
            .0
            .checked_add(1)
            .filter(|records| *records <= MAX_MANIFESTS_PER_ACCOUNT as u64)
            .ok_or(StoreError::Corrupt(
                "trusted manifest account quota exceeded",
            ))?;
        usage.1 = usage
            .1
            .checked_add(stored_bytes)
            .filter(|bytes| *bytes <= MAX_MANIFEST_BYTES_PER_ACCOUNT as u64)
            .ok_or(StoreError::Corrupt(
                "trusted manifest account byte quota exceeded",
            ))?;
    }

    let states = read
        .open_table(schema::MANIFEST_STATE)
        .map_err(StoreError::from)?;
    state::validate_table_shape(&states)
        .map_err(|_| StoreError::Corrupt("trusted manifest state quota exceeded"))?;
    let mut found_accounts = std::collections::BTreeSet::new();
    let mut global = None;
    let mut maximum_revision = 0_u64;
    for entry in states.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let decoded = state::decode(value.value())
            .map_err(|_| StoreError::Corrupt("trusted manifest state is invalid"))?;
        if key.value() == state::GLOBAL_KEY {
            if decoded.records > state::MAX_TRUSTED_MANIFESTS_TOTAL
                || decoded.stored_bytes > state::MAX_TRUSTED_MANIFEST_BYTES_TOTAL
            {
                return Err(StoreError::Corrupt(
                    "trusted manifest global state exceeds quota",
                ));
            }
            global = Some(decoded);
            continue;
        }
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(StoreError::Corrupt(
                "trusted manifest account state key is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(
            key.value()
                .try_into()
                .map_err(|_| StoreError::Corrupt("trusted manifest state key is invalid"))?,
        );
        if decoded.records > MAX_MANIFESTS_PER_ACCOUNT as u64
            || decoded.stored_bytes > MAX_MANIFEST_BYTES_PER_ACCOUNT as u64
        {
            return Err(StoreError::Corrupt(
                "trusted manifest account state exceeds quota",
            ));
        }
        let expected = accounts.get(&account_id).ok_or(StoreError::Corrupt(
            "trusted manifest account state is dangling",
        ))?;
        if !found_accounts.insert(account_id)
            || decoded.records != expected.0
            || decoded.stored_bytes != expected.1
        {
            return Err(StoreError::Corrupt(
                "trusted manifest account state mismatches rows",
            ));
        }
        maximum_revision = maximum_revision.max(decoded.revision);
    }
    if found_accounts.len() != accounts.len() {
        return Err(StoreError::Corrupt(
            "trusted manifest account state is missing",
        ));
    }
    match global {
        Some(global)
            if global.records == global_records
                && global.stored_bytes == global_bytes
                && global.revision >= maximum_revision => {}
        None if global_records == 0 && states.len().map_err(StoreError::from)? == 0 => {}
        _ => {
            return Err(StoreError::Corrupt(
                "trusted manifest global state mismatches rows",
            ));
        }
    }
    Ok(())
}

pub(crate) fn audit_candidates(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let candidates = read
        .open_table(schema::MANIFEST_CANDIDATES)
        .map_err(StoreError::from)?;
    let mut accounts = std::collections::BTreeMap::<AccountId, (u64, u64)>::new();
    let mut global_records = 0_u64;
    let mut global_bytes = 0_u64;
    for entry in candidates.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN + ManifestId::BYTE_LEN
            || value.value().len() > VALUE_HEADER_BYTES + DEVICE_MANIFEST_BODY_BYTES
        {
            return Err(StoreError::Corrupt("manifest candidate row is oversized"));
        }
        global_records = global_records
            .checked_add(1)
            .filter(|records| *records <= candidate_state::MAX_CANDIDATES_TOTAL)
            .ok_or(StoreError::Corrupt("manifest candidate row quota exceeded"))?;
        global_bytes = global_bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| StoreError::Corrupt("manifest candidate byte overflow"))?,
            )
            .filter(|bytes| *bytes <= candidate_state::MAX_CANDIDATE_BYTES_TOTAL)
            .ok_or(StoreError::Corrupt(
                "manifest candidate byte quota exceeded",
            ))?;
        let account_id = AccountId::from_bytes(
            key.value()[..AccountId::BYTE_LEN]
                .try_into()
                .map_err(|_| StoreError::Corrupt("manifest candidate key is invalid"))?,
        );
        let manifest_id = manifest_id_from_key(key.value(), account_id)
            .map_err(|_| StoreError::Corrupt("manifest candidate key is invalid"))?;
        decode_value(value.value(), account_id, manifest_id)
            .map_err(|_| StoreError::Corrupt("manifest candidate value is invalid"))?;
        let usage = accounts.entry(account_id).or_default();
        usage.0 = usage
            .0
            .checked_add(1)
            .filter(|records| *records <= MAX_MANIFEST_CANDIDATES_PER_ACCOUNT as u64)
            .ok_or(StoreError::Corrupt(
                "manifest candidate account quota exceeded",
            ))?;
        usage.1 = usage
            .1
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| StoreError::Corrupt("manifest candidate byte overflow"))?,
            )
            .filter(|bytes| *bytes <= MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT as u64)
            .ok_or(StoreError::Corrupt(
                "manifest candidate account byte quota exceeded",
            ))?;
    }
    let states = read
        .open_table(schema::MANIFEST_CANDIDATE_STATE)
        .map_err(StoreError::from)?;
    candidate_state::validate_table_shape(&states)
        .map_err(|_| StoreError::Corrupt("manifest candidate state quota exceeded"))?;
    let stored = states
        .get(candidate_state::GLOBAL_KEY)
        .map_err(StoreError::from)?
        .map(|value| candidate_state::decode(value.value()))
        .transpose()
        .map_err(|_| StoreError::Corrupt("manifest candidate state is invalid"))?;
    match stored {
        Some(stored) if stored.records == global_records && stored.stored_bytes == global_bytes => {
        }
        None if global_records == 0 && states.len().map_err(StoreError::from)? == 0 => {}
        _ => {
            return Err(StoreError::Corrupt(
                "manifest candidate state mismatches rows",
            ));
        }
    }
    Ok(())
}

fn bounded_manifest_value<T>(table: &T, key: &[u8]) -> Result<Option<Vec<u8>>, ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let value = table.get(key).map_err(StoreError::from)?;
    let Some(value) = value else {
        return Ok(None);
    };
    if value.value().len() > VALUE_HEADER_BYTES + DEVICE_MANIFEST_BODY_BYTES {
        return Err(ManifestStoreError::Corrupt(
            "manifest value exceeds bounded storage size",
        ));
    }
    Ok(Some(value.value().to_vec()))
}

fn manifest_id_from_key(
    key: &[u8],
    account_id: AccountId,
) -> Result<ManifestId, ManifestStoreError> {
    if key.len() != AccountId::BYTE_LEN + ManifestId::BYTE_LEN
        || &key[..AccountId::BYTE_LEN] != account_id.as_bytes()
    {
        return Err(ManifestStoreError::Corrupt(
            "manifest key length or account prefix is invalid",
        ));
    }
    Ok(ManifestId::from_bytes(
        key[AccountId::BYTE_LEN..]
            .try_into()
            .expect("fixed manifest id"),
    ))
}

fn encode_value(canonical: &[u8]) -> Result<Vec<u8>, ManifestStoreError> {
    if canonical.len() > DEVICE_MANIFEST_BODY_BYTES {
        return Err(ManifestStoreError::InvalidManifest);
    }
    let length = u32::try_from(canonical.len()).map_err(|_| ManifestStoreError::InvalidManifest)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

fn decode_value(
    encoded: &[u8],
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<DeviceManifest, ManifestStoreError> {
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_manifest_decode();
    validate_encoded_layout(encoded)?;
    let manifest = decode_canonical_body::<DeviceManifest>(&encoded[VALUE_HEADER_BYTES..])
        .map_err(|_| ManifestStoreError::Corrupt("manifest canonical value is invalid"))?;
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::Corrupt("manifest integrity is invalid"))?;
    if manifest.id_body.account_id != account_id || manifest.manifest_id != manifest_id {
        return Err(ManifestStoreError::Corrupt("manifest storage key mismatch"));
    }
    Ok(manifest)
}

fn validate_encoded_layout(encoded: &[u8]) -> Result<(), ManifestStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(ManifestStoreError::Corrupt(
            "manifest value header is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION {
        return Err(ManifestStoreError::Corrupt(
            "unsupported manifest value version",
        ));
    }
    let declared = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed slice")) as usize;
    if declared > DEVICE_MANIFEST_BODY_BYTES {
        return Err(ManifestStoreError::Corrupt(
            "manifest value exceeds byte quota",
        ));
    }
    if declared != encoded.len() - VALUE_HEADER_BYTES {
        return Err(ManifestStoreError::Corrupt(
            "manifest value length mismatch",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ManifestUsage {
    records: usize,
    stored_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StorageClass {
    Trusted,
    Candidate,
}

impl StorageClass {
    const fn record_limit(self) -> usize {
        match self {
            Self::Trusted => MAX_MANIFESTS_PER_ACCOUNT,
            Self::Candidate => MAX_MANIFEST_CANDIDATES_PER_ACCOUNT,
        }
    }

    const fn byte_limit(self) -> usize {
        match self {
            Self::Trusted => MAX_MANIFEST_BYTES_PER_ACCOUNT,
            Self::Candidate => MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT,
        }
    }

    const fn record_quota_error(self) -> ManifestStoreError {
        match self {
            Self::Trusted => ManifestStoreError::ManifestQuotaExceeded,
            Self::Candidate => ManifestStoreError::CandidateQuotaExceeded,
        }
    }

    const fn byte_quota_error(self) -> ManifestStoreError {
        match self {
            Self::Trusted => ManifestStoreError::ManifestByteQuotaExceeded,
            Self::Candidate => ManifestStoreError::CandidateByteQuotaExceeded,
        }
    }
}

fn scan_account_usage<T>(
    table: &T,
    account_id: AccountId,
    class: StorageClass,
) -> Result<ManifestUsage, ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_manifest_scan();
    let range_start = manifest_key(account_id, ManifestId::from_bytes([0; 32]));
    let range_end = manifest_key(account_id, ManifestId::from_bytes([0xff; 32]));
    let mut usage = ManifestUsage::default();
    for entry in table
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let manifest_id = manifest_id_from_key(key.value(), account_id)?;
        decode_value(value.value(), account_id, manifest_id)?;
        usage.records = usage
            .records
            .checked_add(1)
            .ok_or_else(|| class.record_quota_error())?;
        if usage.records > class.record_limit() {
            return Err(class.record_quota_error());
        }
        usage.stored_bytes = usage.stored_bytes.checked_add(value.value().len()).ok_or(
            ManifestStoreError::Corrupt("manifest account byte usage overflow"),
        )?;
        if usage.stored_bytes > class.byte_limit() {
            return Err(class.byte_quota_error());
        }
    }
    Ok(usage)
}

fn validate_insert_usage(
    class: StorageClass,
    current: ManifestUsage,
    inserted_bytes: usize,
) -> Result<(), ManifestStoreError> {
    if current.records >= class.record_limit() {
        return Err(class.record_quota_error());
    }
    let resulting_bytes = current
        .stored_bytes
        .checked_add(inserted_bytes)
        .ok_or_else(|| class.byte_quota_error())?;
    if resulting_bytes > class.byte_limit() {
        return Err(class.byte_quota_error());
    }
    Ok(())
}

fn validate_page_size(max_records: usize) -> Result<(), ManifestStoreError> {
    if max_records == 0 || max_records > MAX_MANIFEST_PAGE_RECORDS {
        Err(ManifestStoreError::InvalidPageRequest)
    } else {
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("manifest is structurally invalid")]
    InvalidManifest,
    #[error("manifest canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("manifest id collides with a different canonical value")]
    ManifestCollision,
    #[error("trusted manifest state changed before commit")]
    PreparedStateChanged,
    #[error("account exceeds {MAX_MANIFESTS_PER_ACCOUNT} stored manifests")]
    ManifestQuotaExceeded,
    #[error("account exceeds {MAX_MANIFEST_BYTES_PER_ACCOUNT} stored manifest bytes")]
    ManifestByteQuotaExceeded,
    #[error("account exceeds {MAX_MANIFEST_CANDIDATES_PER_ACCOUNT} quarantined candidates")]
    CandidateQuotaExceeded,
    #[error(
        "account exceeds {MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT} quarantined candidate bytes"
    )]
    CandidateByteQuotaExceeded,
    #[error("manifest page request is outside its bounded limits")]
    InvalidPageRequest,
    #[error("manifest storage is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::MailboxInboxId,
        manifest::{ActiveDevices, ManifestIdBody, derive_manifest_id},
        wire::WireVersion,
    };

    use super::*;

    #[test]
    fn quota_boundary_is_exact() {
        assert!(
            validate_insert_usage(
                StorageClass::Trusted,
                ManifestUsage {
                    records: MAX_MANIFESTS_PER_ACCOUNT - 1,
                    stored_bytes: 0,
                },
                1,
            )
            .is_ok()
        );
        assert!(matches!(
            validate_insert_usage(
                StorageClass::Trusted,
                ManifestUsage {
                    records: MAX_MANIFESTS_PER_ACCOUNT,
                    stored_bytes: 0,
                },
                1,
            ),
            Err(ManifestStoreError::ManifestQuotaExceeded)
        ));
    }

    #[test]
    fn stored_byte_quota_boundary_is_exact() {
        assert!(
            validate_insert_usage(
                StorageClass::Trusted,
                ManifestUsage {
                    records: 1,
                    stored_bytes: MAX_MANIFEST_BYTES_PER_ACCOUNT - 7,
                },
                7,
            )
            .is_ok()
        );
        assert!(matches!(
            validate_insert_usage(
                StorageClass::Trusted,
                ManifestUsage {
                    records: 1,
                    stored_bytes: MAX_MANIFEST_BYTES_PER_ACCOUNT - 7,
                },
                8,
            ),
            Err(ManifestStoreError::ManifestByteQuotaExceeded)
        ));
        assert!(matches!(
            validate_insert_usage(
                StorageClass::Trusted,
                ManifestUsage {
                    records: 1,
                    stored_bytes: usize::MAX,
                },
                1,
            ),
            Err(ManifestStoreError::ManifestByteQuotaExceeded)
        ));
    }

    #[test]
    fn candidate_quota_boundaries_are_exact() {
        assert!(
            validate_insert_usage(
                StorageClass::Candidate,
                ManifestUsage {
                    records: MAX_MANIFEST_CANDIDATES_PER_ACCOUNT - 1,
                    stored_bytes: MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT - 7,
                },
                7,
            )
            .is_ok()
        );
        assert!(matches!(
            validate_insert_usage(
                StorageClass::Candidate,
                ManifestUsage {
                    records: MAX_MANIFEST_CANDIDATES_PER_ACCOUNT,
                    stored_bytes: 0,
                },
                1,
            ),
            Err(ManifestStoreError::CandidateQuotaExceeded)
        ));
        assert!(matches!(
            validate_insert_usage(
                StorageClass::Candidate,
                ManifestUsage {
                    records: 1,
                    stored_bytes: MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT - 7,
                },
                8,
            ),
            Err(ManifestStoreError::CandidateByteQuotaExceeded)
        ));
    }

    #[test]
    fn stale_candidate_insert_loses_after_insert_remove_aba() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let candidate = test_manifest(AccountId::from_bytes([40; 32]), 1);
        let read = store.database().begin_read().unwrap();
        let stale = prepare_candidate_insert_in_read(&read, &candidate).unwrap();
        drop(read);

        store.manifests().put_candidate(&candidate).unwrap();
        store
            .manifests()
            .remove_candidate(candidate.id_body.account_id, candidate.manifest_id)
            .unwrap();

        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            apply_prepared_candidate_in_write(&write, &stale),
            Err(ManifestStoreError::PreparedStateChanged)
        ));
    }

    #[test]
    fn account_usage_counts_real_encoded_rows() {
        let temp = tempfile::tempdir().expect("tempdir");
        let account_id = AccountId::from_bytes([41; 32]);
        let store = Store::open(Some(temp.path())).expect("store");
        let values = [test_manifest(account_id, 1), test_manifest(account_id, 2)];
        let expected_bytes = values
            .iter()
            .map(|manifest| {
                let canonical = encode_canonical_body(manifest).expect("canonical");
                encode_value(&canonical).expect("encoded").len()
            })
            .sum();
        let repository = ManifestRepository::new(&store);
        for manifest in &values {
            repository
                .put_into(schema::MANIFESTS, StorageClass::Trusted, manifest)
                .expect("put");
        }

        let read = store.database().begin_read().expect("read");
        let table = read.open_table(schema::MANIFESTS).expect("manifests");
        assert_eq!(
            scan_account_usage(&table, account_id, StorageClass::Trusted).expect("usage"),
            ManifestUsage {
                records: 2,
                stored_bytes: expected_bytes,
            }
        );
    }

    #[test]
    fn trusted_manifest_guard_rejects_missing_or_replaced_exact_row() {
        let temp = tempfile::tempdir().expect("tempdir");
        let account_id = AccountId::from_bytes([42; 32]);
        let store = Store::open(Some(temp.path())).expect("store");
        let manifest = test_manifest(account_id, 1);
        let replacement = test_manifest(account_id, 2);
        let repository = ManifestRepository::new(&store);
        repository
            .put_into(schema::MANIFESTS, StorageClass::Trusted, &manifest)
            .expect("trusted manifest");
        let (key, manifest_bytes) = trusted_record(&manifest).expect("trusted record");
        let (_, replacement_bytes) = trusted_record(&replacement).expect("replacement record");
        let state_key = state::account_key(account_id);

        let read = store.database().begin_read().expect("read state");
        let state_before = read
            .open_table(schema::MANIFEST_STATE)
            .expect("manifest state")
            .get(state_key.as_slice())
            .expect("state read")
            .expect("account state")
            .value()
            .to_vec();
        drop(read);

        let read = store
            .database()
            .begin_read()
            .expect("prepare missing guard");
        let missing_guard = prepare_trusted_manifest_guard_in_read(&read, &manifest)
            .expect("prepare missing guard");
        drop(read);
        let write = store
            .database()
            .begin_write()
            .expect("delete trusted manifest");
        write
            .open_table(schema::MANIFESTS)
            .expect("trusted manifests")
            .remove(key.as_slice())
            .expect("remove trusted manifest");
        write.commit().expect("commit deletion");

        crate::peer_governance::reset_prepared_writer_activity();
        let write = store.database().begin_write().expect("check missing guard");
        let activity_scope = crate::peer_governance::begin_prepared_writer_activity();
        assert!(matches!(
            check_prepared_trusted_manifest_guard_in_write(&write, &missing_guard),
            Err(ManifestStoreError::PreparedStateChanged)
        ));
        drop(activity_scope);
        let activity = crate::peer_governance::prepared_writer_activity();
        assert_eq!(activity.point_reads, 1);
        assert_eq!(activity.manifest_scans, 0);
        assert_eq!(activity.manifest_decodes, 0);
        assert_eq!(activity.manifest_trust_reductions, 0);
        assert_eq!(activity.manifest_quota_computations, 0);
        drop(write);

        let read = store.database().begin_read().expect("read unchanged state");
        assert_eq!(
            read.open_table(schema::MANIFEST_STATE)
                .expect("manifest state")
                .get(state_key.as_slice())
                .expect("state read")
                .expect("account state")
                .value(),
            state_before.as_slice()
        );
        drop(read);

        let write = store
            .database()
            .begin_write()
            .expect("restore trusted manifest");
        write
            .open_table(schema::MANIFESTS)
            .expect("trusted manifests")
            .insert(key.as_slice(), manifest_bytes.as_slice())
            .expect("restore trusted manifest");
        write.commit().expect("commit restore");

        let read = store
            .database()
            .begin_read()
            .expect("prepare replacement guard");
        let replacement_guard = prepare_trusted_manifest_guard_in_read(&read, &manifest)
            .expect("prepare replacement guard");
        drop(read);
        let write = store
            .database()
            .begin_write()
            .expect("replace trusted manifest");
        write
            .open_table(schema::MANIFESTS)
            .expect("trusted manifests")
            .insert(key.as_slice(), replacement_bytes.as_slice())
            .expect("replace trusted manifest");
        write.commit().expect("commit replacement");

        let write = store
            .database()
            .begin_write()
            .expect("check replacement guard");
        assert!(matches!(
            check_prepared_trusted_manifest_guard_in_write(&write, &replacement_guard),
            Err(ManifestStoreError::PreparedStateChanged)
        ));
        drop(write);

        let read = store
            .database()
            .begin_read()
            .expect("read unchanged replacement state");
        assert_eq!(
            read.open_table(schema::MANIFEST_STATE)
                .expect("manifest state")
                .get(state_key.as_slice())
                .expect("state read")
                .expect("account state")
                .value(),
            state_before.as_slice()
        );
    }

    #[test]
    fn persisted_manifest_state_quota_overflow_opens_degraded() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(path).expect("database");
        let write = database.begin_write().expect("write");
        write
            .open_table(schema::MANIFEST_STATE)
            .expect("manifest state")
            .insert(
                state::GLOBAL_KEY,
                state::encode(state::UsageState {
                    revision: 1,
                    records: state::MAX_TRUSTED_MANIFESTS_TOTAL + 1,
                    stored_bytes: 1,
                })
                .as_slice(),
            )
            .expect("insert corrupt state");
        write.commit().expect("commit");
        drop(database);

        // A quota condition never fails the open; the pass after open reports it.
        let reopened = Store::open(Some(temp.path())).expect("reopen");
        reopened.run_deferred_audits();
        assert_eq!(
            reopened.table_state("trusted_manifests"),
            Some(crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn page_record_boundary_is_exact() {
        assert!(validate_page_size(MAX_MANIFEST_PAGE_RECORDS).is_ok());
        assert!(matches!(
            validate_page_size(MAX_MANIFEST_PAGE_RECORDS + 1),
            Err(ManifestStoreError::InvalidPageRequest)
        ));
    }

    fn test_manifest(account_id: AccountId, generation: u32) -> DeviceManifest {
        let id_body = ManifestIdBody {
            version: WireVersion::new(),
            account_id,
            generation,
            governance_heads: GovernanceRefs::new(Vec::new()).expect("governance heads"),
            active_devices: ActiveDevices::new(Vec::new()).expect("active devices"),
            mailbox_inbox_id: MailboxInboxId::from_bytes([generation as u8; 32]),
        };
        DeviceManifest {
            version: WireVersion::new(),
            manifest_id: derive_manifest_id(&id_body).expect("manifest id"),
            id_body,
        }
    }
}
