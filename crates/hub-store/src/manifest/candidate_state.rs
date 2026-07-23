use redb::ReadableTable;

use crate::StoreError;

use super::ManifestStoreError;

const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = 2 + 8 + 8 + 8 + 32;
const DIGEST_DOMAIN: &str = "hub.manifest-candidate-state.v1";

pub(super) const GLOBAL_KEY: &[u8] = b"global";
pub(super) const MAX_CANDIDATES_TOTAL: u64 = 200_000;
pub(super) const MAX_CANDIDATE_BYTES_TOTAL: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UsageState {
    pub(super) revision: u64,
    pub(super) records: u64,
    pub(super) stored_bytes: u64,
}

impl UsageState {
    pub(super) fn inserted(self, inserted_bytes: usize) -> Result<Self, ManifestStoreError> {
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(ManifestStoreError::Corrupt(
                "manifest candidate revision exhausted",
            ))?;
        let records = self
            .records
            .checked_add(1)
            .filter(|records| *records <= MAX_CANDIDATES_TOTAL)
            .ok_or(ManifestStoreError::CandidateQuotaExceeded)?;
        let stored_bytes = self
            .stored_bytes
            .checked_add(
                u64::try_from(inserted_bytes)
                    .map_err(|_| ManifestStoreError::CandidateByteQuotaExceeded)?,
            )
            .filter(|bytes| *bytes <= MAX_CANDIDATE_BYTES_TOTAL)
            .ok_or(ManifestStoreError::CandidateByteQuotaExceeded)?;
        Ok(Self {
            revision,
            records,
            stored_bytes,
        })
    }

    pub(super) fn removed(self, removed_bytes: usize) -> Result<Self, ManifestStoreError> {
        let revision = self
            .revision
            .checked_add(1)
            .ok_or(ManifestStoreError::Corrupt(
                "manifest candidate revision exhausted",
            ))?;
        let records = self
            .records
            .checked_sub(1)
            .ok_or(ManifestStoreError::Corrupt(
                "manifest candidate state underflows",
            ))?;
        let stored_bytes = self
            .stored_bytes
            .checked_sub(u64::try_from(removed_bytes).map_err(|_| {
                ManifestStoreError::Corrupt("manifest candidate byte usage overflows")
            })?)
            .ok_or(ManifestStoreError::Corrupt(
                "manifest candidate byte state underflows",
            ))?;
        if (records == 0) != (stored_bytes == 0) {
            return Err(ManifestStoreError::Corrupt(
                "manifest candidate state is inconsistent",
            ));
        }
        Ok(Self {
            revision,
            records,
            stored_bytes,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RawGuard {
    pub(super) expected: Option<Vec<u8>>,
    pub(super) proposed: Option<Vec<u8>>,
}

pub(super) fn read_guard<T>(table: &T) -> Result<(RawGuard, UsageState), ManifestStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_shape(table)?;
    let expected = table.get(GLOBAL_KEY).map_err(StoreError::from)?;
    if expected
        .as_ref()
        .is_some_and(|value| value.value().len() != VALUE_BYTES)
    {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state has invalid size",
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
    if table.len().map_err(StoreError::from)? > 1 {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state row quota exceeded",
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
                .map_err(|_| ManifestStoreError::Corrupt("candidate state is truncated"))?,
        ) != VALUE_VERSION
        || blake3::derive_key(DIGEST_DOMAIN, &bytes[..26]) != bytes[26..]
    {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state is invalid",
        ));
    }
    let state = UsageState {
        revision: read_u64(bytes, 2)?,
        records: read_u64(bytes, 10)?,
        stored_bytes: read_u64(bytes, 18)?,
    };
    let removed_twice =
        state
            .revision
            .checked_sub(state.records)
            .ok_or(ManifestStoreError::Corrupt(
                "manifest candidate state revision precedes record count",
            ))?;
    if state.revision == 0
        || removed_twice % 2 != 0
        || (state.records == 0) != (state.stored_bytes == 0)
        || state.records > MAX_CANDIDATES_TOTAL
        || state.stored_bytes > MAX_CANDIDATE_BYTES_TOTAL
    {
        return Err(ManifestStoreError::Corrupt(
            "manifest candidate state is inconsistent",
        ));
    }
    Ok(state)
}

fn read_u64(bytes: &[u8], start: usize) -> Result<u64, ManifestStoreError> {
    Ok(u64::from_be_bytes(
        bytes
            .get(start..start + 8)
            .ok_or(ManifestStoreError::Corrupt("candidate state is truncated"))?
            .try_into()
            .map_err(|_| ManifestStoreError::Corrupt("candidate state is truncated"))?,
    ))
}
