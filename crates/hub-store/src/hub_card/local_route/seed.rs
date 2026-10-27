//! Restore and reconciliation seed a verified live card without regressing its discovery epoch.

use super::*;

/// Restore-only seeding from an already complete verified historical authority.
/// Its discovery epoch remains account-wide even when the restored device has
/// a different signer. The historical card grants no current device authority.
pub(crate) fn seed_restored_route_in_write(
    write: &redb::WriteTransaction,
    manifest: &ValidatedManifest,
    verified: &hub_crypto::CryptographicallyVerifiedHubCard,
) -> Result<(), HubCardStoreError> {
    if manifest.manifest() != verified.resolved_manifest() {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let card = verified.card();
    let mut routes = write.open_table(schema::LOCAL_HUB_CARDS)?;
    let previous = audit_routes(&routes)?;
    if let Some(existing) = previous.get(&card.unsigned.account_id) {
        if existing != card {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        return Ok(());
    }
    let bytes = encode_value(&encode_canonical_body(card)?)?;
    let total = previous.values().try_fold(bytes.len(), |total, existing| {
        total
            .checked_add(encode_value(&encode_canonical_body(existing)?)?.len())
            .ok_or(HubCardStoreError::AuthorityMismatch)
    })?;
    if previous.len() >= MAX_LOCAL_ROUTES_TOTAL || total > MAX_LOCAL_ROUTE_BYTES_TOTAL {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    routes.insert(
        card.unsigned.account_id.as_bytes().as_slice(),
        bytes.as_slice(),
    )?;
    Ok(())
}

/// Seeds authenticated historical discovery state during root reconciliation.
/// A strictly newer local discovery epoch is never rolled back.
pub(crate) fn seed_recovery_route_floor_in_write(
    write: &redb::WriteTransaction,
    manifest: &ValidatedManifest,
    verified: &hub_crypto::CryptographicallyVerifiedHubCard,
) -> Result<(), HubCardStoreError> {
    if manifest.manifest() != verified.resolved_manifest() {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let card = verified.card();
    let mut routes = write.open_table(schema::LOCAL_HUB_CARDS)?;
    let previous = audit_routes(&routes)?;
    if previous.get(&card.unsigned.account_id).is_some_and(|old| {
        old.unsigned.rotation_epoch > card.unsigned.rotation_epoch || old == card
    }) {
        return Ok(());
    }
    let bytes = encode_value(&encode_canonical_body(card)?)?;
    let total = previous
        .iter()
        .filter(|(account, _)| **account != card.unsigned.account_id)
        .try_fold(bytes.len(), |total, (_, old)| {
            total
                .checked_add(encode_value(&encode_canonical_body(old)?)?.len())
                .ok_or(HubCardStoreError::AuthorityMismatch)
        })?;
    if (!previous.contains_key(&card.unsigned.account_id)
        && previous.len() >= MAX_LOCAL_ROUTES_TOTAL)
        || total > MAX_LOCAL_ROUTE_BYTES_TOTAL
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    routes.insert(
        card.unsigned.account_id.as_bytes().as_slice(),
        bytes.as_slice(),
    )?;
    Ok(())
}
