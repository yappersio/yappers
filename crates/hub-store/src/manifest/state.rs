use hub_core::ids::AccountId;
use redb::ReadableTable;

use crate::StoreError;

use super::{ManifestStoreError, StorageClass};

const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = 2 + 8 + 8 + 8 + 32;
const DIGEST_DOMAIN: &str = "hub.trusted-manifest-state.v1";

pub(super) const GLOBAL_KEY: &[u8] = b"global";
pub(super) const MAX_TRUSTED_MANIFESTS_TOTAL: u64 = 200_000;
pub(super) const MAX_TRUSTED_MANIFEST_BYTES_TOTAL: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UsageState {
    pub(super) revision: u64,
    pub(super) records: u64,
    pub(super) stored_bytes: u64,
}

impl UsageState {
    pub(super) fn inserted(
        self,
        revision: u64,
        inserted_bytes: usize,
        global: bool,
    ) -> Result<Self, ManifestStoreError> {
        #[cfg(test)]
        crate::peer_governance::record_prepared_writer_manifest_quota();
        let record_limit = if global {
            MAX_TRUSTED_MANIFESTS_TOTAL
        } else {
            StorageClass::Trusted.record_limit() as u64
        };
        let byte_limit = if global {
            MAX_TRUSTED_MANIFEST_BYTES_TOTAL
        } else {
            StorageClass::Trusted.byte_limit() as u64
        };
        let records = self
            .records
            .checked_add(1)
            .filter(|records| *records <= record_limit)
            .ok_or(ManifestStoreError::ManifestQuotaExceeded)?;
        let stored_bytes = self
            .stored_bytes
            .checked_add(
                u64::try_from(inserted_bytes)
                    .map_err(|_| ManifestStoreError::ManifestByteQuotaExceeded)?,
            )
            .filter(|bytes| *bytes <= byte_limit)
            .ok_or(ManifestStoreError::ManifestByteQuotaExceeded)?;
        Ok(Self {
            revision,
            records,
            stored_bytes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RawGuard {
    pub(super) key: Vec<u8>,
    pub(super) expected: Option<Vec<u8>>,
    pub(super) proposed: Option<Vec<u8>>,
}

pub(super) fn read_guard<T>(
    table: &T,
    key: &[u8],
) -> Result<(RawGuard, UsageState), ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let expected = table.get(key).map_err(StoreError::from)?;
    if expected
        .as_ref()
        .is_some_and(|value| value.value().len() != VALUE_BYTES)
    {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state has invalid size",
        ));
    }
    let expected = expected.map(|value| value.value().to_vec());
    let state = expected
        .as_deref()
        .map(decode)
        .transpose()?
        .unwrap_or_default();
    Ok((
        RawGuard {
            key: key.to_vec(),
            expected: expected.clone(),
            proposed: expected,
        },
        state,
    ))
}

pub(super) fn validate_table_shape<T>(table: &T) -> Result<(), ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    if table.len().map_err(StoreError::from)? > MAX_TRUSTED_MANIFESTS_TOTAL + 1 {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state row quota exceeded",
        ));
    }
    Ok(())
}

pub(super) fn encode(value: UsageState) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(VALUE_BYTES);
    bytes.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    bytes.extend_from_slice(&value.revision.to_be_bytes());
    bytes.extend_from_slice(&value.records.to_be_bytes());
    bytes.extend_from_slice(&value.stored_bytes.to_be_bytes());
    bytes.extend_from_slice(&blake3::derive_key(DIGEST_DOMAIN, &bytes));
    bytes
}

pub(super) fn decode(bytes: &[u8]) -> Result<UsageState, ManifestStoreError> {
    if bytes.len() != VALUE_BYTES
        || u16::from_be_bytes(
            bytes[..2]
                .try_into()
                .map_err(|_| ManifestStoreError::Corrupt("manifest state is truncated"))?,
        ) != VALUE_VERSION
        || blake3::derive_key(DIGEST_DOMAIN, &bytes[..26]) != bytes[26..]
    {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state is invalid",
        ));
    }
    let revision = read_u64(bytes, 2)?;
    let records = read_u64(bytes, 10)?;
    let stored_bytes = read_u64(bytes, 18)?;
    if revision == 0 || records == 0 || stored_bytes == 0 {
        return Err(ManifestStoreError::Corrupt(
            "trusted manifest state is empty",
        ));
    }
    Ok(UsageState {
        revision,
        records,
        stored_bytes,
    })
}

pub(super) fn account_key(account_id: AccountId) -> Vec<u8> {
    account_id.as_bytes().to_vec()
}

fn read_u64(bytes: &[u8], start: usize) -> Result<u64, ManifestStoreError> {
    Ok(u64::from_be_bytes(
        bytes
            .get(start..start + 8)
            .ok_or(ManifestStoreError::Corrupt("manifest state is truncated"))?
            .try_into()
            .map_err(|_| ManifestStoreError::Corrupt("manifest state is truncated"))?,
    ))
}
