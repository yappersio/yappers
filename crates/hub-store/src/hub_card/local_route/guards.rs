//! Bounded row guards and sealed digests bind prepared live-card writes to their read snapshot.

use super::*;

/// Reads one bounded row for an exact snapshot guard.
pub(super) fn raw_value(
    read: &redb::ReadTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, HubCardStoreError> {
    let table = read.open_table(table)?;
    table
        .get(key)?
        .map(|value| {
            if value.value().len() > MAX_LOCAL_ROUTE_GUARD_BYTES {
                return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
            }
            Ok(value.value().to_vec())
        })
        .transpose()
}

/// Requires an unchanged bounded row before any prepared write is applied.
pub(super) fn check_guard(
    write: &redb::WriteTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    guard: &LocalRouteRawGuard,
    max_value_bytes: usize,
) -> Result<(), HubCardStoreError> {
    let table = write.open_table(table)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let current = table.get(guard.key.as_slice())?;
    if current
        .as_ref()
        .is_some_and(|value| value.value().len() > max_value_bytes)
        || current.as_ref().map(|value| value.value()) != guard.expected.as_deref()
    {
        return Err(HubCardStoreError::PreparedStateChanged);
    }
    Ok(())
}

/// Applies one already checked row update in the caller transaction.
pub(super) fn apply_guard(
    write: &redb::WriteTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    guard: &LocalRouteRawGuard,
) -> Result<(), HubCardStoreError> {
    if guard.expected == guard.proposed {
        return Ok(());
    }
    let mut table = write.open_table(table)?;
    match &guard.proposed {
        Some(value) => {
            table.insert(guard.key.as_slice(), value.as_slice())?;
        }
        None => {
            table.remove(guard.key.as_slice())?;
        }
    }
    Ok(())
}

/// Preflights the card count and byte quotas before preparing a mutation.
pub(super) fn validate_proposed_route_usage(
    routes: &BTreeMap<AccountId, HubCard>,
    account_id: AccountId,
    proposed: Option<&[u8]>,
    max_records: usize,
    max_bytes: usize,
) -> Result<(), HubCardStoreError> {
    let records = routes.len() - usize::from(routes.contains_key(&account_id))
        + usize::from(proposed.is_some());
    if records > max_records {
        return Err(HubCardStoreError::LocalRouteQuotaExceeded);
    }
    let existing_bytes = routes
        .iter()
        .filter(|(account, _)| **account != account_id)
        .try_fold(0_usize, |total, (_, card)| {
            let canonical = encode_canonical_body(card)?;
            let encoded = encode_value(&canonical)?;
            total
                .checked_add(encoded.len())
                .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)
        })?;
    let bytes = existing_bytes
        .checked_add(proposed.map_or(0, <[u8]>::len))
        .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)?;
    if bytes > max_bytes {
        return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
    }
    Ok(())
}

/// Seals all proposed card and authority guards without trusting a caller digest.
pub(super) fn prepared_local_route_digest(
    prepared: &PreparedLocalRouteMutation,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_LOCAL_ROUTE_DOMAIN);
    hasher.update(&WireVersion::new().code().to_be_bytes());
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(&[match prepared.outcome {
        HubCardPutOutcome::Inserted => 1,
        HubCardPutOutcome::Updated => 2,
        HubCardPutOutcome::AlreadyPresent => 3,
    }]);
    for guard in [
        &prepared.governance_frontier,
        &prepared.manifest_record,
        &prepared.manifest_account_state,
        &prepared.manifest_global_state,
        &prepared.route,
        &prepared.hub_card_descriptor,
        &prepared.hub_card_revision,
    ] {
        digest_guard(&mut hasher, guard)?;
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Commits the exact row key, expected bytes and proposed bytes to a prepared seal.
pub(super) fn digest_guard(
    hasher: &mut blake3::Hasher,
    guard: &LocalRouteRawGuard,
) -> Result<(), HubCardStoreError> {
    let key_len = u64::try_from(guard.key.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    hasher.update(&key_len.to_be_bytes());
    hasher.update(&guard.key);
    for value in [&guard.expected, &guard.proposed] {
        match value {
            Some(value) => {
                if value.len() > MAX_LOCAL_ROUTE_GUARD_BYTES {
                    return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
                }
                hasher.update(&[1]);
                hasher.update(&(value.len() as u64).to_be_bytes());
                hasher.update(blake3::hash(value).as_bytes());
            }
            None => {
                hasher.update(&[0]);
            }
        }
    }
    Ok(())
}

/// Seals exact expected card bytes and the proposed descriptor revision.
pub(super) fn prepared_local_route_removal_digest(
    prepared: &PreparedLocalRouteRemoval,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-local-mailbox-route-removal.v1");
    hasher.update(prepared.account_id.as_bytes());
    for guard in [&prepared.route, &prepared.hub_card_revision] {
        digest_guard(&mut hasher, guard)?;
    }
    Ok(*hasher.finalize().as_bytes())
}

/// Seals the conflicting card, authority rows and exact removal guards.
pub(super) fn prepared_conflicted_local_route_removal_digest(
    prepared: &PreparedConflictedLocalRouteRemoval,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher =
        blake3::Hasher::new_derive_key("hub.prepared-conflicted-local-route-removal.v1");
    hasher.update(&prepared.removal.digest());
    digest_guard(&mut hasher, &prepared.governance_frontier)?;
    digest_guard(&mut hasher, &prepared.manifest_record)?;
    digest_guard(&mut hasher, &prepared.manifest_account_state)?;
    digest_guard(&mut hasher, &prepared.manifest_global_state)?;
    hasher.update(&encode_canonical_body(&prepared.conflicted_card)?);
    Ok(*hasher.finalize().as_bytes())
}
