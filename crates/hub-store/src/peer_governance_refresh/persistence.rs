pub(super) fn marker_in_write(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<Option<PeerGovernanceRefresh>, PeerGovernanceRefreshStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .get(refresh_key(local, peer).as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_marker(value.value()))
        .transpose()
}

pub(crate) fn refresh_exists_in_write(
    write: &WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, PeerGovernanceStoreError> {
    Ok(write
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .get(refresh_key(local, peer).as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

pub(crate) fn refresh_exists_in_read(
    read: &redb::ReadTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, PeerGovernanceStoreError> {
    Ok(read
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .get(refresh_key(local, peer).as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

pub(super) fn put_marker(
    write: &WriteTransaction,
    marker: &PeerGovernanceRefresh,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    marker.validate()?;
    write
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .insert(
            refresh_key(marker.local_account, marker.peer_account).as_slice(),
            encode_exact(marker)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn decode_marker(
    bytes: &[u8],
) -> Result<PeerGovernanceRefresh, PeerGovernanceRefreshStoreError> {
    let marker: PeerGovernanceRefresh = decode_exact(bytes)?;
    marker.validate()?;
    Ok(marker)
}

pub(super) fn load_staging(
    write: &WriteTransaction,
    marker: &PeerGovernanceRefresh,
) -> Result<Vec<RootGovernanceEnvelope>, PeerGovernanceRefreshStoreError> {
    let table = write
        .open_table(schema::PEER_GOVERNANCE_STAGING)
        .map_err(StoreError::from)?;
    let (start, end) = staging_range(
        marker.local_account,
        marker.peer_account,
        marker.request.request_id,
    );
    let mut operations = Vec::new();
    let mut bytes = 0_u64;
    for row in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        let operation_id = GovernanceOpId::from_bytes(
            key.value()[96..128]
                .try_into()
                .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?,
        );
        let operation: RootGovernanceEnvelope = decode_exact(value.value())?;
        if operation.unsigned.governance_op_id != operation_id {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        bytes = bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?,
            )
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        operations.push(operation);
    }
    if operations.len() as u64 != marker.staged_record_count || bytes != marker.staged_bytes {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok(operations)
}

pub(super) fn remove_staging(
    write: &WriteTransaction,
    marker: &PeerGovernanceRefresh,
    account: &mut repository_usage::PeerGovernanceUsage,
    directory: &mut repository_usage::PeerGovernanceDirectoryUsage,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    let (start, end) = staging_range(
        marker.local_account,
        marker.peer_account,
        marker.request.request_id,
    );
    let mut table = write
        .open_table(schema::PEER_GOVERNANCE_STAGING)
        .map_err(StoreError::from)?;
    let rows = table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .map(|row| {
            row.map(|(key, value)| (key.value().to_vec(), value.value().len()))
                .map_err(StoreError::from)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = rows.iter().try_fold(0_u64, |total, (_, bytes)| {
        total.checked_add(u64::try_from(*bytes).ok()?)
    });
    if rows.len() as u64 != marker.staged_record_count || bytes != Some(marker.staged_bytes) {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    for (key, _) in rows {
        table.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    account.staging_record_count = account
        .staging_record_count
        .checked_sub(marker.staged_record_count)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    account.staging_bytes = account
        .staging_bytes
        .checked_sub(marker.staged_bytes)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    directory.staging_record_count = directory
        .staging_record_count
        .checked_sub(marker.staged_record_count)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    directory.staging_bytes = directory
        .staging_bytes
        .checked_sub(marker.staged_bytes)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    Ok(())
}

pub(super) fn add_staging_usage(
    account: &mut repository_usage::PeerGovernanceUsage,
    directory: &mut repository_usage::PeerGovernanceDirectoryUsage,
    bytes: u64,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    account.staging_record_count = account
        .staging_record_count
        .checked_add(1)
        .filter(|count| *count <= MAX_STAGED_RECORDS_PER_ACCOUNT)
        .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
    account.staging_bytes = account
        .staging_bytes
        .checked_add(bytes)
        .filter(|count| *count <= MAX_STAGED_BYTES_PER_ACCOUNT)
        .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
    directory.staging_record_count = directory
        .staging_record_count
        .checked_add(1)
        .filter(|count| *count <= MAX_STAGED_RECORDS_PER_DIRECTORY)
        .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
    directory.staging_bytes = directory
        .staging_bytes
        .checked_add(bytes)
        .filter(|count| *count <= MAX_STAGED_BYTES_PER_DIRECTORY)
        .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
    Ok(())
}

pub(super) fn account_usage(
    write: &WriteTransaction,
    local: AccountId,
) -> Result<repository_usage::PeerGovernanceUsage, PeerGovernanceRefreshStoreError> {
    let usage = write
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?
        .get(local.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()?
        .unwrap_or_else(|| repository_usage::PeerGovernanceUsage::zero(local));
    if usage.local_account != local {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok(usage)
}

pub(super) fn directory_usage(
    write: &WriteTransaction,
) -> Result<repository_usage::PeerGovernanceDirectoryUsage, PeerGovernanceRefreshStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)
}

pub(super) fn persist_usage(
    write: &WriteTransaction,
    account: &repository_usage::PeerGovernanceUsage,
    directory: &repository_usage::PeerGovernanceDirectoryUsage,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    write
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?
        .insert(
            account.local_account.as_bytes().as_slice(),
            repository_usage::encode_peer_governance_usage(account)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    write
        .open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .insert(
            repository_usage::DIRECTORY_USAGE_KEY.as_slice(),
            repository_usage::encode_peer_governance_directory_usage(directory)?.as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}

pub(super) fn durable(write: &mut WriteTransaction) -> Result<(), PeerGovernanceRefreshStoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

pub(super) fn encode_exact<T: Serialize>(
    value: &T,
) -> Result<Vec<u8>, PeerGovernanceRefreshStoreError> {
    postcard::to_allocvec(value).map_err(|_| PeerGovernanceRefreshStoreError::Canonical)
}

pub(super) fn decode_exact<T>(bytes: &[u8]) -> Result<T, PeerGovernanceRefreshStoreError>
where
    T: for<'de> Deserialize<'de> + Serialize,
{
    let (value, remainder) = postcard::take_from_bytes::<T>(bytes)
        .map_err(|_| PeerGovernanceRefreshStoreError::Canonical)?;
    if !remainder.is_empty() || encode_exact(&value)? != bytes {
        return Err(PeerGovernanceRefreshStoreError::Canonical);
    }
    Ok(value)
}

pub(super) fn refresh_key(local: AccountId, peer: AccountId) -> [u8; REFRESH_KEY_BYTES] {
    let mut key = [0_u8; REFRESH_KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

pub(super) fn decode_refresh_key(
    key: &[u8],
) -> Result<(AccountId, AccountId), PeerGovernanceRefreshStoreError> {
    if key.len() != REFRESH_KEY_BYTES {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    let local = AccountId::from_bytes(key[..32].try_into().expect("local"));
    let peer = AccountId::from_bytes(key[32..].try_into().expect("peer"));
    if local == peer {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok((local, peer))
}

pub(super) fn staging_key(
    local: AccountId,
    peer: AccountId,
    request: PeerGovernanceRequestId,
    operation: GovernanceOpId,
) -> [u8; STAGING_KEY_BYTES] {
    let mut key = [0_u8; STAGING_KEY_BYTES];
    key[..32].copy_from_slice(local.as_bytes());
    key[32..64].copy_from_slice(peer.as_bytes());
    key[64..96].copy_from_slice(request.as_bytes());
    key[96..].copy_from_slice(operation.as_bytes());
    key
}

pub(super) fn staging_range(
    local: AccountId,
    peer: AccountId,
    request: PeerGovernanceRequestId,
) -> ([u8; STAGING_KEY_BYTES], [u8; STAGING_KEY_BYTES]) {
    (
        staging_key(local, peer, request, GovernanceOpId::from_bytes([0; 32])),
        staging_key(local, peer, request, GovernanceOpId::from_bytes([0xff; 32])),
    )
}

pub(super) fn decode_staging_key(
    key: &[u8],
) -> Result<
    (
        AccountId,
        AccountId,
        PeerGovernanceRequestId,
        GovernanceOpId,
    ),
    PeerGovernanceRefreshStoreError,
> {
    if key.len() != STAGING_KEY_BYTES {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    let local = AccountId::from_bytes(key[..32].try_into().expect("local"));
    let peer = AccountId::from_bytes(key[32..64].try_into().expect("peer"));
    if local == peer {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok((
        local,
        peer,
        PeerGovernanceRequestId::from_bytes(key[64..96].try_into().expect("request")),
        GovernanceOpId::from_bytes(key[96..].try_into().expect("operation")),
    ))
}
use super::*;
