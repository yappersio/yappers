//! Prepared live-card removal preserves authority guards and atomic descriptor revision updates.

use super::*;

/// Prepares exact card removal and one monotonic descriptor revision change.
pub(crate) fn prepare_removal_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<PreparedLocalRouteRemoval, HubCardStoreError> {
    let route = raw_value(read, schema::LOCAL_HUB_CARDS, account_id.as_bytes())?;

    let revision = raw_value(
        read,
        schema::HUB_CARD_CURRENT,
        CURRENT_DESCRIPTOR_REVISION_KEY,
    )?;
    let proposed_revision = if route.is_some() {
        Some(
            encode_current_revision(
                revision
                    .as_deref()
                    .map(decode_current_revision)
                    .transpose()?
                    .unwrap_or(0)
                    .checked_add(1)
                    .filter(|revision| *revision != 0)
                    .ok_or(HubCardStoreError::Corrupt(
                        "current HubCard descriptor revision exhausted",
                    ))?,
            )?
            .to_vec(),
        )
    } else {
        revision.clone()
    };
    let mut prepared = PreparedLocalRouteRemoval {
        account_id,
        route: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: route,
            proposed: None,
        },

        hub_card_revision: LocalRouteRawGuard {
            key: CURRENT_DESCRIPTOR_REVISION_KEY.to_vec(),
            expected: revision,
            proposed: proposed_revision,
        },
        digest: [0; 32],
        _seal: PreparedLocalRouteRemovalSeal,
    };
    prepared.digest = prepared_local_route_removal_digest(&prepared)?;
    Ok(prepared)
}

/// Prepares removal of a conflicting card with the verified authority snapshot.
pub(crate) fn prepare_conflicted_removal_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[GovernanceEnvelope],
) -> Result<PreparedConflictedLocalRouteRemoval, HubCardStoreError> {
    let target_manifest = validated_manifest.manifest();
    if card.unsigned.account_id != target_manifest.id_body.account_id
        || card.unsigned.manifest_id != target_manifest.manifest_id
        || card.unsigned.manifest_generation != target_manifest.id_body.generation
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    hub_crypto::verify_hub_card(card, target_manifest)?;
    let authority = persisted_route_authority(read, target_manifest, governance)?;
    let account_id = card.unsigned.account_id;
    let current = {
        let routes = read.open_table(schema::LOCAL_HUB_CARDS)?;
        audit_routes(&routes)?
            .remove(&account_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?
    };
    match validate_prepared_transition(read, &current, card, &authority) {
        Err(HubCardStoreError::ManifestLineageConflicted) => {}
        Err(error) => return Err(error),
        Ok(()) => {
            return Err(HubCardStoreError::Corrupt(
                "prepared local route removal has no verified conflict",
            ));
        }
    }

    let governance_frontier = raw_value(read, schema::GOVERNANCE_FRONTIER, account_id.as_bytes())?;
    let manifest_key = manifest::manifest_key(account_id, target_manifest.manifest_id);
    let manifest_record = raw_value(read, schema::MANIFESTS, &manifest_key)?
        .ok_or(HubCardStoreError::AuthorityMismatch)?;
    let manifest_account_state = raw_value(read, schema::MANIFEST_STATE, account_id.as_bytes())?
        .ok_or(HubCardStoreError::AuthorityMismatch)?;
    let manifest_global_state = raw_value(
        read,
        schema::MANIFEST_STATE,
        TRUSTED_MANIFEST_GLOBAL_STATE_KEY,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    let removal = prepare_removal_in_read(read, account_id)?;
    let mut prepared = PreparedConflictedLocalRouteRemoval {
        removal,
        conflicted_card: card.clone(),
        governance_frontier: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: governance_frontier.clone(),
            proposed: governance_frontier,
        },
        manifest_record: LocalRouteRawGuard {
            key: manifest_key,
            expected: Some(manifest_record.clone()),
            proposed: Some(manifest_record),
        },
        manifest_account_state: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: Some(manifest_account_state.clone()),
            proposed: Some(manifest_account_state),
        },
        manifest_global_state: LocalRouteRawGuard {
            key: TRUSTED_MANIFEST_GLOBAL_STATE_KEY.to_vec(),
            expected: Some(manifest_global_state.clone()),
            proposed: Some(manifest_global_state),
        },
        digest: [0; 32],
        _seal: PreparedConflictedLocalRouteRemovalSeal,
    };
    prepared.digest = prepared_conflicted_local_route_removal_digest(&prepared)?;
    Ok(prepared)
}

/// Checks sealed removal against the exact current card and descriptor rows.
pub(crate) fn check_prepared_removal_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteRemoval,
) -> Result<CheckedLocalRouteRemoval<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_local_route_removal_digest(prepared)? {
        return Err(HubCardStoreError::Corrupt(
            "prepared local route removal digest is invalid",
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
        &prepared.hub_card_revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    Ok(CheckedLocalRouteRemoval { prepared, write })
}

/// Checks every authority and removal guard before resolving a conflicting card.
pub(crate) fn check_prepared_conflicted_removal_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedConflictedLocalRouteRemoval,
) -> Result<CheckedConflictedLocalRouteRemoval<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_conflicted_local_route_removal_digest(prepared)? {
        return Err(HubCardStoreError::Corrupt(
            "prepared conflicted local route removal digest is invalid",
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
    check_prepared_removal_in_write(write, &prepared.removal)?;
    Ok(CheckedConflictedLocalRouteRemoval { prepared, write })
}

/// Removes the guarded card and updates the descriptor revision atomically.
pub(crate) fn apply_checked_removal_in_write(
    checked: CheckedLocalRouteRemoval<'_, '_>,
) -> Result<(), HubCardStoreError> {
    apply_guard(
        checked.write,
        schema::LOCAL_HUB_CARDS,
        &checked.prepared.route,
    )?;

    apply_guard(
        checked.write,
        schema::HUB_CARD_CURRENT,
        &checked.prepared.hub_card_revision,
    )
}

/// Applies removal only after the conflicting authority was checked.
pub(crate) fn apply_checked_conflicted_removal_in_write(
    checked: CheckedConflictedLocalRouteRemoval<'_, '_>,
) -> Result<(), HubCardStoreError> {
    apply_checked_removal_in_write(CheckedLocalRouteRemoval {
        prepared: &checked.prepared.removal,
        write: checked.write,
    })
}
