//! Bounded trusted-manifest persistence and isolated candidate quarantine.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, ManifestId},
    limits::DEVICE_MANIFEST_BODY_BYTES,
    manifest::DeviceManifest,
};
use hub_viewbase::ValidatedManifest;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
pub const MAX_MANIFESTS_PER_ACCOUNT: usize = 4_096;
pub const MAX_MANIFEST_BYTES_PER_ACCOUNT: usize = 64 * 1024 * 1024;
pub const MAX_MANIFEST_CANDIDATES_PER_ACCOUNT: usize = 512;
pub const MAX_MANIFEST_CANDIDATE_BYTES_PER_ACCOUNT: usize = 16 * 1024 * 1024;
pub const MAX_MANIFEST_PAGE_RECORDS: usize = 256;
const MAX_MANIFEST_PAGE_BYTES: usize = 16 * 1024 * 1024;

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
        let outcome = put_trusted_in_write(&write, validated)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn put_candidate(
        &self,
        manifest: &DeviceManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        self.put_into(
            schema::MANIFEST_CANDIDATES,
            StorageClass::Candidate,
            manifest,
        )
    }

    pub fn promote_candidate(
        &self,
        validated: &ValidatedManifest,
    ) -> Result<ManifestPutOutcome, ManifestStoreError> {
        let manifest = validated.manifest();
        manifest
            .validate_integrity()
            .map_err(|_| ManifestStoreError::InvalidManifest)?;
        let canonical = encode_canonical_body(manifest)?;
        let encoded = encode_value(&canonical)?;
        let account_id = manifest.id_body.account_id;
        let manifest_id = manifest.manifest_id;
        let key = manifest_key(account_id, manifest_id);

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

        let outcome;
        {
            let mut trusted = write
                .open_table(schema::MANIFESTS)
                .map_err(StoreError::from)?;
            let mut candidates = write
                .open_table(schema::MANIFEST_CANDIDATES)
                .map_err(StoreError::from)?;
            let trusted_usage = scan_account_usage(&trusted, account_id, StorageClass::Trusted)?;
            let candidate = candidates
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|candidate| candidate.value().to_vec());
            let candidate_present = match candidate.as_deref() {
                Some(candidate) => {
                    decode_value(candidate, account_id, manifest_id)?;
                    if candidate != encoded.as_slice() {
                        return Err(ManifestStoreError::ManifestCollision);
                    }
                    true
                }
                None => false,
            };

            let existing = trusted
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|existing| existing.value().to_vec());
            outcome = match existing.as_deref() {
                Some(existing) => {
                    decode_value(existing, account_id, manifest_id)?;
                    if existing != encoded.as_slice() {
                        return Err(ManifestStoreError::ManifestCollision);
                    }
                    ManifestPutOutcome::AlreadyPresent
                }
                None => {
                    validate_insert_usage(StorageClass::Trusted, trusted_usage, encoded.len())?;
                    trusted
                        .insert(key.as_slice(), encoded.as_slice())
                        .map_err(StoreError::from)?;
                    ManifestPutOutcome::Inserted
                }
            };
            if candidate_present {
                candidates
                    .remove(key.as_slice())
                    .map_err(StoreError::from)?;
            }
        }
        if outcome == ManifestPutOutcome::Inserted {
            invalidate_account_view_checkpoint(&write, account_id)?;
        }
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
        if class == StorageClass::Trusted {
            invalidate_account_view_checkpoint(&write, account_id)?;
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
        let encoded = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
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
        let key = manifest_key(account_id, manifest_id);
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
        let removed = {
            let mut table = write
                .open_table(schema::MANIFEST_CANDIDATES)
                .map_err(StoreError::from)?;
            table
                .remove(key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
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

pub(crate) fn put_trusted_in_write(
    write: &redb::WriteTransaction,
    validated: &ValidatedManifest,
) -> Result<ManifestPutOutcome, ManifestStoreError> {
    let manifest = validated.manifest();
    manifest
        .validate_integrity()
        .map_err(|_| ManifestStoreError::InvalidManifest)?;
    let canonical = encode_canonical_body(manifest)?;
    let encoded = encode_value(&canonical)?;
    let account_id = manifest.id_body.account_id;
    let manifest_id = manifest.manifest_id;
    let key = manifest_key(account_id, manifest_id);
    let mut trusted = write
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    let usage = scan_account_usage(&trusted, account_id, StorageClass::Trusted)?;
    let outcome = if let Some(existing) = trusted.get(key.as_slice()).map_err(StoreError::from)? {
        let existing = existing.value();
        decode_value(existing, account_id, manifest_id)?;
        if existing != encoded.as_slice() {
            return Err(ManifestStoreError::ManifestCollision);
        }
        ManifestPutOutcome::AlreadyPresent
    } else {
        validate_insert_usage(StorageClass::Trusted, usage, encoded.len())?;
        trusted
            .insert(key.as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        ManifestPutOutcome::Inserted
    };
    drop(trusted);
    if outcome == ManifestPutOutcome::Inserted {
        invalidate_account_view_checkpoint(write, account_id)?;
        crate::activity_retention::dirty_in_write(write, account_id)?;
    }
    Ok(outcome)
}

fn invalidate_account_view_checkpoint(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<(), ManifestStoreError> {
    crate::account_view::invalidate_in_write(write, account_id).map_err(ManifestStoreError::Store)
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

pub(crate) fn trusted_manifest_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<Option<DeviceManifest>, ManifestStoreError> {
    let table = write
        .open_table(schema::MANIFESTS)
        .map_err(StoreError::from)?;
    trusted_manifest_from_table(&table, account_id, manifest_id)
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

fn manifest_key(account_id: AccountId, manifest_id: ManifestId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + ManifestId::BYTE_LEN);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(manifest_id.as_bytes());
    key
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
