//! Point guards validate current authority before applying one atomic live-card mutation.

use super::*;

/// Checks the sealed mutation and every point guard before a writer changes state.
pub(crate) fn check_prepared_refresh_route_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteMutation,
) -> Result<CheckedLocalRouteMutation<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_local_route_digest(prepared)?
        || prepared.account_id
            != AccountId::from_bytes(
                prepared.route.key.as_slice().try_into().map_err(|_| {
                    HubCardStoreError::Corrupt("prepared local route key is invalid")
                })?,
            )
    {
        return Err(HubCardStoreError::Corrupt(
            "prepared local route digest is invalid",
        ));
    }
    check_guard(
        write,
        schema::GOVERNANCE_FRONTIER,
        &prepared.governance_frontier,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFESTS,
        &prepared.manifest_record,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFEST_STATE,
        &prepared.manifest_account_state,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFEST_STATE,
        &prepared.manifest_global_state,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_HUB_CARDS,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;

    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_descriptor,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    Ok(CheckedLocalRouteMutation { prepared, write })
}

/// Applies the guarded live card and descriptor revision in the caller transaction.
pub(crate) fn apply_checked_refresh_route_in_write(
    checked: CheckedLocalRouteMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    let prepared = checked.prepared;
    apply_guard(checked.write, schema::LOCAL_HUB_CARDS, &prepared.route)?;

    apply_guard(
        checked.write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_revision,
    )?;
    Ok(prepared.outcome)
}

/// Checks card guards while the caller atomically adopts the matching authority.
pub(crate) fn check_prepared_adopted_route_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteMutation,
) -> Result<CheckedLocalRouteMutation<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_local_route_digest(prepared)? {
        return Err(HubCardStoreError::Corrupt(
            "prepared adopted local route digest is invalid",
        ));
    }
    check_guard(
        write,
        schema::LOCAL_HUB_CARDS,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;

    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_descriptor,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    Ok(CheckedLocalRouteMutation { prepared, write })
}

/// Checks the selected authority and every guarded card row in the caller writer.
pub(crate) fn check_prepared_selected_route_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteMutation,
) -> Result<CheckedLocalRouteMutation<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_local_route_digest(prepared)? {
        return Err(HubCardStoreError::Corrupt(
            "prepared selected local route digest is invalid",
        ));
    }
    check_guard(
        write,
        schema::GOVERNANCE_FRONTIER,
        &prepared.governance_frontier,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFESTS,
        &prepared.manifest_record,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFEST_STATE,
        &prepared.manifest_account_state,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::MANIFEST_STATE,
        &prepared.manifest_global_state,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_HUB_CARDS,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;

    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_descriptor,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    check_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    Ok(CheckedLocalRouteMutation { prepared, write })
}

/// Applies a checked card alongside the caller authority adoption.
pub(crate) fn apply_checked_adopted_route_in_write(
    checked: CheckedLocalRouteMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    apply_checked_refresh_route_in_write(checked)
}
