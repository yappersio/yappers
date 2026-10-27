//! Read snapshots prepare exact live-card mutations; no writer or network operation runs here.

use super::*;

/// Prepares a card update against the exact persisted current authority.
pub(crate) fn prepare_refresh_route_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[GovernanceEnvelope],
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(read, validated_manifest.manifest(), card, governance, true)
}

/// Prepares a selected card update against a verified authority snapshot.
pub(crate) fn prepare_selected_refresh_route_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[GovernanceEnvelope],
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(read, validated_manifest.manifest(), card, governance, true)
}

/// Prepares the card that will accompany an atomic authority adoption.
pub(crate) fn prepare_adopted_refresh_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    card: &HubCard,
    governance: &[GovernanceEnvelope],
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(read, target_manifest, card, governance, false)
}

/// Binds one canonical card and every required read row to the proposed revision.
pub(super) fn prepare_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    card: &HubCard,
    governance: &[GovernanceEnvelope],

    require_persisted_target: bool,
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    if card.unsigned.account_id != target_manifest.id_body.account_id
        || card.unsigned.manifest_id != target_manifest.manifest_id
        || card.unsigned.manifest_generation != target_manifest.id_body.generation
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    hub_crypto::verify_hub_card(card, target_manifest)?;
    let proposed_authority = if require_persisted_target {
        persisted_route_authority(read, target_manifest, governance)?
    } else {
        authority_from_governance(target_manifest.clone(), governance)?
    };
    let account_id = card.unsigned.account_id;
    let governance_frontier = raw_value(read, schema::GOVERNANCE_FRONTIER, account_id.as_bytes())?;
    let manifest_key = manifest::manifest_key(account_id, target_manifest.manifest_id);
    let manifest_record = raw_value(read, schema::MANIFESTS, &manifest_key)?;
    if require_persisted_target && manifest_record.is_none() {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let manifest_account_state = raw_value(read, schema::MANIFEST_STATE, account_id.as_bytes())?
        .ok_or(HubCardStoreError::AuthorityMismatch)?;
    let manifest_global_state = raw_value(
        read,
        schema::MANIFEST_STATE,
        TRUSTED_MANIFEST_GLOBAL_STATE_KEY,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;

    let routes = {
        let table = read.open_table(schema::LOCAL_HUB_CARDS)?;
        audit_routes(&table)?
    };

    let current_local = routes.get(&account_id).cloned();
    let previous = current_local.as_ref();
    if let Some(previous) = previous {
        validate_prepared_transition(read, previous, card, &proposed_authority)?;
    }

    let route_key = account_id.as_bytes().to_vec();
    let expected_route = raw_value(read, schema::LOCAL_HUB_CARDS, &route_key)?;
    let proposed_route = Some(encode_value(&encode_canonical_body(card)?)?);
    let outcome = if current_local
        .as_ref()
        .is_some_and(|current| current == card)
    {
        HubCardPutOutcome::AlreadyPresent
    } else if previous.is_some() {
        HubCardPutOutcome::Updated
    } else {
        HubCardPutOutcome::Inserted
    };

    validate_proposed_route_usage(
        &routes,
        account_id,
        proposed_route.as_deref(),
        MAX_LOCAL_ROUTES_TOTAL,
        MAX_LOCAL_ROUTE_BYTES_TOTAL,
    )?;

    let descriptors = read.open_table(schema::HUB_CARD_CURRENT)?;
    let expected_descriptor =
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?;
    let expected_revision =
        bounded_descriptor_value(&descriptors, CURRENT_DESCRIPTOR_REVISION_KEY)?;
    let current_revision = expected_revision
        .as_deref()
        .map(decode_current_revision)
        .transpose()?
        .unwrap_or(0);
    let changed = expected_route != proposed_route;
    let proposed_revision = if changed {
        Some(
            encode_current_revision(
                current_revision
                    .checked_add(1)
                    .filter(|revision| *revision != 0)
                    .ok_or(HubCardStoreError::Corrupt(
                        "current HubCard descriptor revision exhausted",
                    ))?,
            )?
            .to_vec(),
        )
    } else {
        expected_revision.clone()
    };

    let mut prepared = PreparedLocalRouteMutation {
        account_id,
        outcome,
        governance_frontier: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: governance_frontier.clone(),
            proposed: governance_frontier,
        },
        manifest_record: LocalRouteRawGuard {
            key: manifest_key,
            expected: manifest_record.clone(),
            proposed: manifest_record,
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
        route: LocalRouteRawGuard {
            key: route_key.clone(),
            expected: expected_route,
            proposed: proposed_route,
        },

        hub_card_descriptor: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: expected_descriptor.clone(),
            proposed: expected_descriptor,
        },
        hub_card_revision: LocalRouteRawGuard {
            key: CURRENT_DESCRIPTOR_REVISION_KEY.to_vec(),
            expected: expected_revision,
            proposed: proposed_revision,
        },
        digest: [0; 32],
        _seal: PreparedLocalRouteSeal,
    };
    prepared.digest = prepared_local_route_digest(&prepared)?;
    Ok(prepared)
}
