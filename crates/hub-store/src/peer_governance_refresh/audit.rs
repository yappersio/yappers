use std::collections::{BTreeMap, BTreeSet};

use hub_core::peer_governance::PeerGovernanceFrontier;
use redb::{ReadableDatabase, ReadableTable};

use super::*;

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    audit_inner(database).map_err(|error| match error {
        PeerGovernanceRefreshStoreError::Store(error) => error,
        _ => StoreError::Corrupt("peer-governance refresh repository audit failed"),
    })
}

fn audit_inner(database: &redb::Database) -> Result<(), PeerGovernanceRefreshStoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let markers = read
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?;
    let staging = read
        .open_table(schema::PEER_GOVERNANCE_STAGING)
        .map_err(StoreError::from)?;
    let mut marker_pairs = BTreeSet::new();
    let mut expected_staging_keys = BTreeSet::new();
    let mut expected_accounts = BTreeMap::<AccountId, (u32, u64, u64)>::new();
    let mut expected_directory = (0_u32, 0_u64, 0_u64);

    for row in markers.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (local, peer) = decode_refresh_key(key.value())?;
        let marker = decode_marker(value.value())?;
        if marker.local_account != local
            || marker.peer_account != peer
            || !marker_pairs.insert((local, peer))
        {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        let account = expected_accounts.entry(local).or_default();
        account.0 = account
            .0
            .checked_add(1)
            .filter(|count| *count <= MAX_REFRESHES_PER_ACCOUNT)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        expected_directory.0 = expected_directory
            .0
            .checked_add(1)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;

        let (start, end) = staging_range(local, peer, marker.request.request_id);
        let mut record_count = 0_u64;
        let mut canonical_bytes = 0_u64;
        for staged in staging
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (staged_key, staged_value) = staged.map_err(StoreError::from)?;
            let (stored_local, stored_peer, request_id, operation_id) =
                decode_staging_key(staged_key.value())?;
            if stored_local != local
                || stored_peer != peer
                || request_id != marker.request.request_id
                || !expected_staging_keys.insert(staged_key.value().to_vec())
            {
                return Err(PeerGovernanceRefreshStoreError::Corrupt);
            }
            let envelope: RootGovernanceEnvelope = decode_exact(staged_value.value())?;
            if envelope.unsigned.governance_op_id != operation_id
                || envelope.unsigned.id_body.account_id != peer
            {
                return Err(PeerGovernanceRefreshStoreError::Corrupt);
            }
            verify_governance_operation_crypto(peer, &envelope)
                .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?;
            record_count = record_count
                .checked_add(1)
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
            canonical_bytes = canonical_bytes
                .checked_add(
                    u64::try_from(staged_value.value().len())
                        .map_err(|_| PeerGovernanceRefreshStoreError::QuotaExceeded)?,
                )
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        }
        if record_count != marker.staged_record_count || canonical_bytes != marker.staged_bytes {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        account.1 = account
            .1
            .checked_add(record_count)
            .filter(|count| *count <= MAX_STAGED_RECORDS_PER_ACCOUNT)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        account.2 = account
            .2
            .checked_add(canonical_bytes)
            .filter(|bytes| *bytes <= MAX_STAGED_BYTES_PER_ACCOUNT)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        expected_directory.1 = expected_directory
            .1
            .checked_add(record_count)
            .filter(|count| *count <= MAX_STAGED_RECORDS_PER_DIRECTORY)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        expected_directory.2 = expected_directory
            .2
            .checked_add(canonical_bytes)
            .filter(|bytes| *bytes <= MAX_STAGED_BYTES_PER_DIRECTORY)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
    }

    for row in staging.iter().map_err(StoreError::from)? {
        let (key, _) = row.map_err(StoreError::from)?;
        decode_staging_key(key.value())?;
        if !expected_staging_keys.contains(key.value()) {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
    }

    let frontiers = read
        .open_table(schema::PEER_GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    for row in frontiers.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let (local, peer) = decode_refresh_key(key.value())?;
        let frontier =
            hub_core::codec::decode_canonical_body::<PeerGovernanceFrontier>(value.value())
                .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?;
        if frontier.refresh_required != marker_pairs.contains(&(local, peer)) {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
    }

    let usage = read
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?;
    for row in usage.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        let account_id = AccountId::from_bytes(key.value().try_into().expect("account"));
        let observed = repository_usage::decode_peer_governance_usage(value.value())?;
        let expected = expected_accounts.remove(&account_id).unwrap_or_default();
        if observed.refresh_count != expected.0
            || observed.staging_record_count != expected.1
            || observed.staging_bytes != expected.2
        {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
    }
    if !expected_accounts.is_empty() {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    let directory = read
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    if directory.refresh_count != expected_directory.0
        || directory.staging_record_count != expected_directory.1
        || directory.staging_bytes != expected_directory.2
    {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok(())
}
