//! Bounded current/historical card reads and startup audits confer no mailbox authorization.

use super::*;

/// Reads a local card only when its exact current governance authority is available.
pub(crate) fn current_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    let route = {
        let table = read.open_table(schema::LOCAL_HUB_CARDS)?;
        audit_routes(&table)?.get(&account_id).cloned()
    };
    if let Some(card) = &route {
        exact_authority_in_read(read, card)?;
    }
    Ok(route)
}

/// Reads a retained local card only under its authenticated historical authority.
pub(crate) fn historical_current_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    let route = {
        let table = read.open_table(schema::LOCAL_HUB_CARDS)?;
        audit_routes(&table)?.get(&account_id).cloned()
    };
    if let Some(card) = &route {
        historical_authority_in_read(read, card)?;
    }
    Ok(route)
}

/// Decodes every bounded canonical live card and verifies its account key.
pub(super) fn audit_routes<T>(table: &T) -> Result<BTreeMap<AccountId, HubCard>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_bounds(table)?;
    let mut routes = BTreeMap::new();
    for entry in table.iter()? {
        let (key, value) = entry?;
        let account_id = decode_account_key(key.value())?;
        let card = decode_value(value.value())?;
        if card.unsigned.account_id != account_id {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox route authority layout is invalid",
            ));
        }
        if routes.insert(account_id, card).is_some() {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox route account is duplicated",
            ));
        }
    }
    Ok(routes)
}

/// Rejects card tables exceeding their finite count or physical byte limits.
pub(super) fn validate_table_bounds<T>(table: &T) -> Result<(), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    if usize::try_from(table.len()?).unwrap_or(usize::MAX) > MAX_LOCAL_ROUTES_TOTAL {
        return Err(HubCardStoreError::LocalRouteQuotaExceeded);
    }
    let mut bytes = 0_usize;
    for entry in table.iter()? {
        let (_, value) = entry?;
        bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)?;
        if bytes > MAX_LOCAL_ROUTE_BYTES_TOTAL {
            return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
        }
    }
    Ok(())
}

/// Decodes one exact-length nonzero account table key.
pub(super) fn decode_account_key(key: &[u8]) -> Result<AccountId, HubCardStoreError> {
    Ok(AccountId::from_bytes(key.try_into().map_err(|_| {
        HubCardStoreError::Corrupt("local mailbox route key is invalid")
    })?))
}

/// Audits retained local cards and their complete authenticated authority at startup.
#[cfg(test)]
pub(crate) fn audit(database: &redb::Database) -> Result<(), crate::StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::LOCAL_HUB_CARDS)?;
    let routes = audit_routes(&table)
        .map_err(|_| StoreError::Corrupt("local live-card startup audit failed"))?;
    for card in routes.values() {
        audited_authority_in_read(&read, card)
            .map_err(|_| StoreError::Corrupt("local live-card authority audit failed"))?;
    }
    Ok(())
}
