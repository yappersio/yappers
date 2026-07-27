use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    ids::{AccountId, GovernanceOpId},
    limits::{DEFAULT_MAILBOX_COPY_TTL_MS, HUB_CARD_NETWORK_BODY_BYTES},
    manifest::{DeviceManifest, TransportBinding},
    wire::WireVersion,
};
use hub_viewbase::{ValidatedManifest, validate_complete_governance};
use redb::{ReadableDatabase, ReadableTable, TableDefinition};

use crate::{
    StoreError, TransportBindingSelector, governance, manifest, schema,
    transport_binding::{
        TransportBindingCommitToken, enforce_commit_token_for_binding,
        enforce_current_binding_in_read, enforce_current_binding_in_write,
        prepare_commit_token_for_binding_in_read, prepare_selected_binding_mutation_in_read,
        selected_binding_in_read,
    },
};

use super::{
    CURRENT_DESCRIPTOR_REVISION_KEY, HubCardPutOutcome, HubCardStoreError,
    MAX_CURRENT_DESCRIPTOR_BYTES, MailboxGraceRouteSnapshot, bounded_descriptor_value,
    decode_current_revision, decode_value, encode_current_revision, encode_value,
};

const GRACE_VALUE_VERSION: u16 = 1;
const GRACE_HEADER_BYTES: usize = 2 + 8 + 8 + 4;
const MAX_LOCAL_ROUTES_TOTAL: usize = 64;
const MAX_LOCAL_ROUTE_BYTES_TOTAL: usize = 16 * 1024 * 1024;
const MAX_LOCAL_ROUTE_GUARD_BYTES: usize = HUB_CARD_NETWORK_BODY_BYTES + 16 * 1024;
const PREPARED_LOCAL_ROUTE_DOMAIN: &str = "hub.prepared-local-mailbox-route.v1";
const TRUSTED_MANIFEST_GLOBAL_STATE_KEY: &[u8] = b"global";

#[derive(Clone)]
struct StoredGraceRoute {
    card: HubCard,
    expires_at_ms: u64,
}

#[derive(Clone)]
struct RouteAuthority {
    manifest: DeviceManifest,
    reachable: BTreeSet<GovernanceOpId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalRouteRawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedLocalRouteMutation {
    account_id: AccountId,
    outcome: HubCardPutOutcome,
    governance_frontier: LocalRouteRawGuard,
    manifest_record: LocalRouteRawGuard,
    manifest_account_state: LocalRouteRawGuard,
    manifest_global_state: LocalRouteRawGuard,
    transport: Option<TransportBindingCommitToken>,
    transport_binding: TransportBinding,
    route: LocalRouteRawGuard,
    local_grace: LocalRouteRawGuard,
    hub_card_descriptor: LocalRouteRawGuard,
    hub_card_revision: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedLocalRouteSeal,
}

impl PreparedLocalRouteMutation {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) const fn transport_binding(&self) -> &TransportBinding {
        &self.transport_binding
    }

    pub(crate) fn changed(&self) -> bool {
        self.route.expected != self.route.proposed
            || self.local_grace.expected != self.local_grace.proposed
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedLocalRouteRemoval {
    account_id: AccountId,
    route: LocalRouteRawGuard,
    local_grace: LocalRouteRawGuard,
    hub_card_revision: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedLocalRouteRemovalSeal,
}

impl PreparedLocalRouteRemoval {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn changed(&self) -> bool {
        self.route.expected.is_some() || self.local_grace.expected.is_some()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedConflictedLocalRouteRemoval {
    removal: PreparedLocalRouteRemoval,
    conflicted_card: HubCard,
    governance_frontier: LocalRouteRawGuard,
    manifest_record: LocalRouteRawGuard,
    manifest_account_state: LocalRouteRawGuard,
    manifest_global_state: LocalRouteRawGuard,
    digest: [u8; 32],
    _seal: PreparedConflictedLocalRouteRemovalSeal,
}

impl PreparedConflictedLocalRouteRemoval {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) const fn transport_binding(&self) -> &TransportBinding {
        &self.conflicted_card.unsigned.transport_binding
    }
}

#[derive(Clone, Debug)]
struct PreparedLocalRouteRemovalSeal;

#[derive(Clone, Debug)]
struct PreparedConflictedLocalRouteRemovalSeal;

pub(crate) struct CheckedLocalRouteRemoval<'prepared, 'write> {
    prepared: &'prepared PreparedLocalRouteRemoval,
    write: &'write redb::WriteTransaction,
}

pub(crate) struct CheckedConflictedLocalRouteRemoval<'prepared, 'write> {
    prepared: &'prepared PreparedConflictedLocalRouteRemoval,
    write: &'write redb::WriteTransaction,
}

#[derive(Clone, Debug)]
struct PreparedLocalRouteSeal;

pub(crate) struct CheckedLocalRouteMutation<'prepared, 'write> {
    prepared: &'prepared PreparedLocalRouteMutation,
    write: &'write redb::WriteTransaction,
}

pub(crate) fn prepare_refresh_route_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[RootGovernanceEnvelope],
    now_ms: u64,
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(
        read,
        validated_manifest.manifest(),
        card,
        governance,
        now_ms,
        true,
        true,
    )
}

pub(crate) fn prepare_selected_refresh_route_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[RootGovernanceEnvelope],
    now_ms: u64,
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(
        read,
        validated_manifest.manifest(),
        card,
        governance,
        now_ms,
        true,
        false,
    )
}

pub(crate) fn prepare_adopted_refresh_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    card: &HubCard,
    governance: &[RootGovernanceEnvelope],
    now_ms: u64,
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    prepare_route_in_read(
        read,
        target_manifest,
        card,
        governance,
        now_ms,
        false,
        false,
    )
}

fn prepare_route_in_read(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    card: &HubCard,
    governance: &[RootGovernanceEnvelope],
    now_ms: u64,
    require_persisted_target: bool,
    require_persisted_transport: bool,
) -> Result<PreparedLocalRouteMutation, HubCardStoreError> {
    if card.unsigned.account_id != target_manifest.id_body.account_id
        || card.unsigned.manifest_id != target_manifest.manifest_id
        || card.unsigned.manifest_generation != target_manifest.id_body.generation
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    hub_crypto::verify_hub_card(card, target_manifest)?;
    let transport = if require_persisted_transport {
        Some(
            prepare_commit_token_for_binding_in_read(read, &card.unsigned.transport_binding)
                .map_err(|_| HubCardStoreError::AuthorityMismatch)?,
        )
    } else {
        None
    };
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
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)?
    };
    let local_grace_routes = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        audit_grace(&table)?
    };
    let current_local = routes.get(&account_id).cloned();
    let previous = current_local.as_ref();
    if let Some(previous) = previous {
        validate_prepared_transition(read, previous, card, &proposed_authority)?;
    }

    let route_key = account_id.as_bytes().to_vec();
    let expected_route = raw_value(read, schema::LOCAL_MAILBOX_ROUTES, &route_key)?;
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

    let expected_local_grace = raw_value(read, schema::LOCAL_MAILBOX_ROUTE_GRACE, &route_key)?;
    let active_local_grace = local_grace_routes
        .get(&account_id)
        .filter(|route| route.expires_at_ms > now_ms)
        .cloned();
    let active_grace = active_local_grace.as_ref().map(|route| &route.card);
    let grace_to_store = if let Some(previous) = previous
        && !same_mailbox_service(previous, card)
    {
        if previous.unsigned.mailbox_inbox_id != card.unsigned.mailbox_inbox_id
            || previous.unsigned.friend_submission_secret != card.unsigned.friend_submission_secret
        {
            return Err(HubCardStoreError::GraceCapabilityMismatch);
        }
        if active_grace.is_some_and(|active| !same_mailbox_service(active, card)) {
            return Err(HubCardStoreError::GraceRotationInProgress);
        }
        Some(encode_grace(previous, now_ms)?)
    } else {
        None
    };
    let proposed_local_grace = grace_to_store.or_else(|| {
        active_local_grace
            .as_ref()
            .and_then(|_| expected_local_grace.clone())
    });

    validate_proposed_route_usage(
        &routes,
        account_id,
        proposed_route.as_deref(),
        MAX_LOCAL_ROUTES_TOTAL,
        MAX_LOCAL_ROUTE_BYTES_TOTAL,
    )?;
    validate_proposed_grace_usage(
        &local_grace_routes,
        account_id,
        proposed_local_grace.as_deref(),
    )?;

    let descriptors = read
        .open_table(schema::HUB_CARD_CURRENT)
        .map_err(StoreError::from)?;
    let expected_descriptor =
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?;
    let expected_revision =
        bounded_descriptor_value(&descriptors, CURRENT_DESCRIPTOR_REVISION_KEY)?;
    let current_revision = expected_revision
        .as_deref()
        .map(decode_current_revision)
        .transpose()?
        .unwrap_or(0);
    let changed = expected_route != proposed_route || expected_local_grace != proposed_local_grace;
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
        transport,
        transport_binding: card.unsigned.transport_binding.clone(),
        route: LocalRouteRawGuard {
            key: route_key.clone(),
            expected: expected_route,
            proposed: proposed_route,
        },
        local_grace: LocalRouteRawGuard {
            key: route_key.clone(),
            expected: expected_local_grace,
            proposed: proposed_local_grace,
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
    let transport = prepared
        .transport
        .as_ref()
        .ok_or(HubCardStoreError::Corrupt(
            "adopted local route requires the adopted writer path",
        ))?;
    enforce_commit_token_for_binding(write, transport, &prepared.transport_binding)
        .map_err(|_| HubCardStoreError::PreparedStateChanged)?;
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
        schema::LOCAL_MAILBOX_ROUTES,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &prepared.local_grace,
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

pub(crate) fn apply_checked_refresh_route_in_write(
    checked: CheckedLocalRouteMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    let prepared = checked.prepared;
    apply_guard(checked.write, schema::LOCAL_MAILBOX_ROUTES, &prepared.route)?;
    apply_guard(
        checked.write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &prepared.local_grace,
    )?;
    apply_guard(
        checked.write,
        schema::HUB_CARD_CURRENT,
        &prepared.hub_card_revision,
    )?;
    Ok(prepared.outcome)
}

fn persisted_route_authority(
    read: &redb::ReadTransaction,
    target_manifest: &DeviceManifest,
    incoming: &[RootGovernanceEnvelope],
) -> Result<RouteAuthority, HubCardStoreError> {
    let trusted = manifest::trusted_manifest_in_read(
        read,
        target_manifest.id_body.account_id,
        target_manifest.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    if trusted != *target_manifest {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let current = governance::snapshot_in_read(read, target_manifest.id_body.account_id)?;
    let complete =
        validate_complete_governance(target_manifest.id_body.account_id, &current.operations)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?
        .manifest()
        != target_manifest
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    if !incoming.is_empty() {
        let current_by_id = current
            .operations
            .iter()
            .map(|operation| (operation.unsigned.governance_op_id, operation))
            .collect::<BTreeMap<_, _>>();
        let incoming_by_id = incoming
            .iter()
            .map(|operation| (operation.unsigned.governance_op_id, operation))
            .collect::<BTreeMap<_, _>>();
        if current_by_id.len() != current.operations.len()
            || incoming_by_id.len() != incoming.len()
            || current_by_id != incoming_by_id
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
    }
    authority_from_governance(target_manifest.clone(), &current.operations)
}

fn validate_prepared_transition(
    read: &redb::ReadTransaction,
    previous: &HubCard,
    proposed: &HubCard,
    proposed_authority: &RouteAuthority,
) -> Result<(), HubCardStoreError> {
    if proposed.unsigned.rotation_epoch < previous.unsigned.rotation_epoch {
        return Err(HubCardStoreError::RotationEpochRollback {
            installed: previous.unsigned.rotation_epoch,
            proposed: proposed.unsigned.rotation_epoch,
        });
    }
    if proposed.unsigned.rotation_epoch == previous.unsigned.rotation_epoch
        && !same_account_route(previous, proposed)
    {
        return Err(HubCardStoreError::RotationEpochConflicted {
            epoch: proposed.unsigned.rotation_epoch,
        });
    }
    let previous = historical_authority_in_read(read, previous)?;
    match manifest_relation(&previous, proposed_authority) {
        super::state::ManifestRelation::Same | super::state::ManifestRelation::ExistingAncestor => {
            Ok(())
        }
        super::state::ManifestRelation::ProposedAncestor => {
            Err(HubCardStoreError::ManifestLineageRollback)
        }
        super::state::ManifestRelation::Incomparable => {
            Err(HubCardStoreError::ManifestLineageConflicted)
        }
    }
}

fn raw_value(
    read: &redb::ReadTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<Option<Vec<u8>>, HubCardStoreError> {
    let table = read.open_table(table).map_err(StoreError::from)?;
    table
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| {
            if value.value().len() > MAX_LOCAL_ROUTE_GUARD_BYTES {
                return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
            }
            Ok(value.value().to_vec())
        })
        .transpose()
}

fn check_guard(
    write: &redb::WriteTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    guard: &LocalRouteRawGuard,
    max_value_bytes: usize,
) -> Result<(), HubCardStoreError> {
    let table = write.open_table(table).map_err(StoreError::from)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
    if current
        .as_ref()
        .is_some_and(|value| value.value().len() > max_value_bytes)
        || current.as_ref().map(|value| value.value()) != guard.expected.as_deref()
    {
        return Err(HubCardStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn apply_guard(
    write: &redb::WriteTransaction,
    table: TableDefinition<'static, &'static [u8], &'static [u8]>,
    guard: &LocalRouteRawGuard,
) -> Result<(), HubCardStoreError> {
    if guard.expected == guard.proposed {
        return Ok(());
    }
    let mut table = write.open_table(table).map_err(StoreError::from)?;
    match &guard.proposed {
        Some(value) => {
            table
                .insert(guard.key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(guard.key.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

fn validate_proposed_route_usage(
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

fn validate_proposed_grace_usage(
    routes: &BTreeMap<AccountId, StoredGraceRoute>,
    account_id: AccountId,
    proposed: Option<&[u8]>,
) -> Result<(), HubCardStoreError> {
    let records = routes.len() - usize::from(routes.contains_key(&account_id))
        + usize::from(proposed.is_some());
    if records > MAX_LOCAL_ROUTES_TOTAL {
        return Err(HubCardStoreError::LocalRouteQuotaExceeded);
    }
    let existing_bytes = routes
        .iter()
        .filter(|(account, _)| **account != account_id)
        .try_fold(0_usize, |total, (_, route)| {
            let canonical = encode_canonical_body(&route.card)?;
            let encoded = encode_value(&canonical)?;
            total
                .checked_add(GRACE_HEADER_BYTES + encoded.len())
                .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)
        })?;
    if existing_bytes
        .checked_add(proposed.map_or(0, <[u8]>::len))
        .is_none_or(|bytes| bytes > MAX_LOCAL_ROUTE_BYTES_TOTAL)
    {
        return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
    }
    Ok(())
}

fn prepared_local_route_digest(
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
        &prepared.local_grace,
        &prepared.hub_card_descriptor,
        &prepared.hub_card_revision,
    ] {
        digest_guard(&mut hasher, guard)?;
    }
    match &prepared.transport {
        Some(transport) => hasher.update(&transport.digest()),
        None => hasher.update(&[0; 32]),
    };
    hasher.update(&encode_canonical_body(&prepared.transport_binding)?);
    Ok(*hasher.finalize().as_bytes())
}

pub(crate) fn check_prepared_adopted_route_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteMutation,
) -> Result<CheckedLocalRouteMutation<'prepared, 'write>, HubCardStoreError> {
    if prepared.transport.is_some() || prepared.digest != prepared_local_route_digest(prepared)? {
        return Err(HubCardStoreError::Corrupt(
            "prepared adopted local route digest is invalid",
        ));
    }
    check_guard(
        write,
        schema::LOCAL_MAILBOX_ROUTES,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &prepared.local_grace,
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

pub(crate) fn check_prepared_selected_route_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedLocalRouteMutation,
    selected_binding: &TransportBinding,
) -> Result<CheckedLocalRouteMutation<'prepared, 'write>, HubCardStoreError> {
    if prepared.transport.is_some()
        || prepared.transport_binding() != selected_binding
        || prepared.digest != prepared_local_route_digest(prepared)?
    {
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
        schema::LOCAL_MAILBOX_ROUTES,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &prepared.local_grace,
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

pub(crate) fn apply_checked_adopted_route_in_write(
    checked: CheckedLocalRouteMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    enforce_current_binding_in_write(checked.write, &checked.prepared.transport_binding)
        .map_err(|_| HubCardStoreError::PreparedStateChanged)?;
    apply_checked_refresh_route_in_write(checked)
}

fn digest_guard(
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

pub(super) fn current_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    let route = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)?.get(&account_id).cloned()
    };
    if let Some(card) = &route {
        exact_authority_in_read(read, card)?;
    }
    Ok(route)
}

pub(super) fn historical_current_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<HubCard>, HubCardStoreError> {
    let route = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)?.get(&account_id).cloned()
    };
    if let Some(card) = &route {
        historical_authority_in_read(read, card)?;
    }
    Ok(route)
}

pub(super) fn grace_in_read(
    read: &redb::ReadTransaction,
    current: &HubCard,
    now_ms: u64,
) -> Result<Option<MailboxGraceRouteSnapshot>, HubCardStoreError> {
    let Some(stored) = load_active_grace_in_read(read, current.unsigned.account_id, now_ms)? else {
        return Ok(None);
    };
    validate_grace_relation_in_read(read, current, &stored.card)?;
    Ok(Some(MailboxGraceRouteSnapshot {
        card: stored.card,
        expires_at_ms: stored.expires_at_ms,
    }))
}

pub(crate) fn prepare_removal_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<PreparedLocalRouteRemoval, HubCardStoreError> {
    let route = raw_value(read, schema::LOCAL_MAILBOX_ROUTES, account_id.as_bytes())?;
    let local_grace = raw_value(
        read,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        account_id.as_bytes(),
    )?;
    let revision = raw_value(
        read,
        schema::HUB_CARD_CURRENT,
        CURRENT_DESCRIPTOR_REVISION_KEY,
    )?;
    let proposed_revision = if route.is_some() || local_grace.is_some() {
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
        local_grace: LocalRouteRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: local_grace,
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

pub(crate) fn prepare_conflicted_removal_in_read(
    read: &redb::ReadTransaction,
    validated_manifest: &ValidatedManifest,
    card: &HubCard,
    governance: &[RootGovernanceEnvelope],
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
        let routes = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&routes)?
            .remove(&account_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?
    };
    match validate_prepared_transition(read, &current, card, &authority) {
        Err(
            HubCardStoreError::ManifestLineageConflicted
            | HubCardStoreError::RotationEpochConflicted { .. },
        ) => {}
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
        schema::LOCAL_MAILBOX_ROUTES,
        &prepared.route,
        MAX_LOCAL_ROUTE_GUARD_BYTES,
    )?;
    check_guard(
        write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &prepared.local_grace,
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

pub(crate) fn check_prepared_conflicted_removal_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedConflictedLocalRouteRemoval,
    selected_binding: &TransportBinding,
) -> Result<CheckedConflictedLocalRouteRemoval<'prepared, 'write>, HubCardStoreError> {
    if prepared.digest != prepared_conflicted_local_route_removal_digest(prepared)?
        || prepared.transport_binding() != selected_binding
    {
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

pub(crate) fn apply_checked_removal_in_write(
    checked: CheckedLocalRouteRemoval<'_, '_>,
) -> Result<(), HubCardStoreError> {
    apply_guard(
        checked.write,
        schema::LOCAL_MAILBOX_ROUTES,
        &checked.prepared.route,
    )?;
    apply_guard(
        checked.write,
        schema::LOCAL_MAILBOX_ROUTE_GRACE,
        &checked.prepared.local_grace,
    )?;
    apply_guard(
        checked.write,
        schema::HUB_CARD_CURRENT,
        &checked.prepared.hub_card_revision,
    )
}

pub(crate) fn apply_checked_conflicted_removal_in_write(
    checked: CheckedConflictedLocalRouteRemoval<'_, '_>,
) -> Result<(), HubCardStoreError> {
    apply_checked_removal_in_write(CheckedLocalRouteRemoval {
        prepared: &checked.prepared.removal,
        write: checked.write,
    })
}

fn prepared_local_route_removal_digest(
    prepared: &PreparedLocalRouteRemoval,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-local-mailbox-route-removal.v1");
    hasher.update(prepared.account_id.as_bytes());
    for guard in [
        &prepared.route,
        &prepared.local_grace,
        &prepared.hub_card_revision,
    ] {
        digest_guard(&mut hasher, guard)?;
    }
    Ok(*hasher.finalize().as_bytes())
}

fn prepared_conflicted_local_route_removal_digest(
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

fn validate_grace_relation_in_read(
    read: &redb::ReadTransaction,
    current: &HubCard,
    grace_card: &HubCard,
) -> Result<(), HubCardStoreError> {
    validate_grace_shape(current, grace_card)?;
    let current = exact_authority_in_read(read, current)?;
    let grace = historical_authority_in_read(read, grace_card)?;
    if !matches!(
        manifest_relation(&grace, &current),
        super::state::ManifestRelation::Same | super::state::ManifestRelation::ExistingAncestor
    ) {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace authority does not precede current authority",
        ));
    }
    Ok(())
}

fn validate_grace_shape(current: &HubCard, grace_card: &HubCard) -> Result<(), HubCardStoreError> {
    if current.unsigned.account_id != grace_card.unsigned.account_id
        || current.unsigned.mailbox_inbox_id != grace_card.unsigned.mailbox_inbox_id
        || current.unsigned.friend_submission_secret != grace_card.unsigned.friend_submission_secret
        || current.unsigned.rotation_epoch <= grace_card.unsigned.rotation_epoch
        || same_mailbox_service(current, grace_card)
    {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace route does not precede current route",
        ));
    }
    Ok(())
}

fn same_account_route(left: &HubCard, right: &HubCard) -> bool {
    left.unsigned.mailbox_service_endpoint_id == right.unsigned.mailbox_service_endpoint_id
        && left.unsigned.mailbox_service_direct_addresses
            == right.unsigned.mailbox_service_direct_addresses
        && left.unsigned.mailbox_service_relay_urls == right.unsigned.mailbox_service_relay_urls
        && left.unsigned.mailbox_inbox_id == right.unsigned.mailbox_inbox_id
        && left.unsigned.friend_submission_secret == right.unsigned.friend_submission_secret
}

fn same_mailbox_service(left: &HubCard, right: &HubCard) -> bool {
    left.unsigned.mailbox_service_endpoint_id == right.unsigned.mailbox_service_endpoint_id
}

fn manifest_relation(
    existing: &RouteAuthority,
    proposed: &RouteAuthority,
) -> super::state::ManifestRelation {
    if existing.manifest.manifest_id == proposed.manifest.manifest_id {
        return super::state::ManifestRelation::Same;
    }
    let existing_is_ancestor = existing
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| proposed.reachable.contains(head));
    let proposed_is_ancestor = proposed
        .manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .all(|head| existing.reachable.contains(head));
    match (existing_is_ancestor, proposed_is_ancestor) {
        (true, false) => super::state::ManifestRelation::ExistingAncestor,
        (false, true) => super::state::ManifestRelation::ProposedAncestor,
        (true, true) => super::state::ManifestRelation::Same,
        (false, false) => super::state::ManifestRelation::Incomparable,
    }
}

fn exact_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::verify_hub_card(card, &manifest)?;
    enforce_current_binding_in_read(read, &card.unsigned.transport_binding)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &governance.operations)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?
        .manifest()
        != &manifest
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    authority_from_governance(manifest, &governance.operations)
}

fn historical_authority_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<RouteAuthority, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::verify_hub_card(card, &manifest)?;
    enforce_current_binding_in_read(read, &card.unsigned.transport_binding)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    authority_from_governance(manifest, &governance.operations)
}

fn authority_from_governance(
    manifest: DeviceManifest,
    operations: &[RootGovernanceEnvelope],
) -> Result<RouteAuthority, HubCardStoreError> {
    let operations = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut pending = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations
            .get(&operation_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?;
        pending.extend(operation.unsigned.id_body.parents.as_slice());
    }
    Ok(RouteAuthority {
        manifest,
        reachable,
    })
}

fn load_active_grace_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    now_ms: u64,
) -> Result<Option<StoredGraceRoute>, HubCardStoreError> {
    let table = read
        .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
        .map_err(StoreError::from)?;
    Ok(audit_grace(&table)?
        .get(&account_id)
        .filter(|route| route.expires_at_ms > now_ms)
        .cloned())
}

fn audit_routes<T>(table: &T) -> Result<BTreeMap<AccountId, HubCard>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_bounds(table)?;
    let mut routes = BTreeMap::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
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

fn audit_grace<T>(table: &T) -> Result<BTreeMap<AccountId, StoredGraceRoute>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    validate_table_bounds(table)?;
    let mut routes = BTreeMap::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let account_id = decode_account_key(key.value())?;
        let route = decode_grace(account_id, value.value())?;
        if routes.insert(account_id, route).is_some() {
            return Err(HubCardStoreError::Corrupt(
                "local mailbox grace account is duplicated",
            ));
        }
    }
    Ok(routes)
}

fn validate_table_bounds<T>(table: &T) -> Result<(), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    if usize::try_from(table.len().map_err(StoreError::from)?).unwrap_or(usize::MAX)
        > MAX_LOCAL_ROUTES_TOTAL
    {
        return Err(HubCardStoreError::LocalRouteQuotaExceeded);
    }
    let mut bytes = 0_usize;
    for entry in table.iter().map_err(StoreError::from)? {
        let (_, value) = entry.map_err(StoreError::from)?;
        bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::LocalRouteByteQuotaExceeded)?;
        if bytes > MAX_LOCAL_ROUTE_BYTES_TOTAL {
            return Err(HubCardStoreError::LocalRouteByteQuotaExceeded);
        }
    }
    Ok(())
}

fn decode_account_key(key: &[u8]) -> Result<AccountId, HubCardStoreError> {
    Ok(AccountId::from_bytes(key.try_into().map_err(|_| {
        HubCardStoreError::Corrupt("local mailbox route key is invalid")
    })?))
}

fn encode_grace(card: &HubCard, started_at_ms: u64) -> Result<Vec<u8>, HubCardStoreError> {
    let expires_at_ms = started_at_ms
        .checked_add(DEFAULT_MAILBOX_COPY_TTL_MS)
        .ok_or(HubCardStoreError::GraceExpiryOverflow)?;
    let canonical = hub_core::codec::encode_canonical_body(card)?;
    let encoded_card = encode_value(&canonical)?;
    let length = u32::try_from(encoded_card.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    let mut encoded = Vec::with_capacity(GRACE_HEADER_BYTES + encoded_card.len());
    encoded.extend_from_slice(&GRACE_VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&started_at_ms.to_be_bytes());
    encoded.extend_from_slice(&expires_at_ms.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(&encoded_card);
    Ok(encoded)
}

fn decode_grace(
    account_id: AccountId,
    encoded: &[u8],
) -> Result<StoredGraceRoute, HubCardStoreError> {
    if encoded.len() < GRACE_HEADER_BYTES {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace value is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed version")) != GRACE_VALUE_VERSION {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace value version is unsupported",
        ));
    }
    let started_at_ms = u64::from_be_bytes(encoded[2..10].try_into().expect("fixed start"));
    let expires_at_ms = u64::from_be_bytes(encoded[10..18].try_into().expect("fixed expiry"));
    if started_at_ms.checked_add(DEFAULT_MAILBOX_COPY_TTL_MS) != Some(expires_at_ms) {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace expiry is invalid",
        ));
    }
    let declared = u32::from_be_bytes(encoded[18..22].try_into().expect("fixed length")) as usize;
    if declared > HUB_CARD_NETWORK_BODY_BYTES + 6 || declared != encoded.len() - GRACE_HEADER_BYTES
    {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace length is invalid",
        ));
    }
    let card = decode_value(&encoded[GRACE_HEADER_BYTES..])?;
    if card.unsigned.account_id != account_id {
        return Err(HubCardStoreError::Corrupt(
            "local mailbox grace account is invalid",
        ));
    }
    Ok(StoredGraceRoute {
        card,
        expires_at_ms,
    })
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), crate::StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let routes = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox route startup audit failed"))?
    };
    let local_grace = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        audit_grace(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox grace startup audit failed"))?
    };
    for (account_id, card) in &routes {
        exact_authority_in_read(&read, card)
            .map_err(|_| StoreError::Corrupt("local mailbox route authority audit failed"))?;
        if let Some(grace_card) = local_grace.get(account_id) {
            validate_grace_shape(card, &grace_card.card)
                .map_err(|_| StoreError::Corrupt("local mailbox grace relation is invalid"))?;
            let current = exact_authority_in_read(&read, card)
                .map_err(|_| StoreError::Corrupt("local mailbox route authority audit failed"))?;
            let grace = historical_authority_in_read(&read, &grace_card.card)
                .map_err(|_| StoreError::Corrupt("local mailbox grace authority is invalid"))?;
            if !matches!(
                manifest_relation(&grace, &current),
                super::state::ManifestRelation::Same
                    | super::state::ManifestRelation::ExistingAncestor
            ) {
                return Err(StoreError::Corrupt(
                    "local mailbox grace authority relation is invalid",
                ));
            }
        }
    }
    if local_grace
        .keys()
        .any(|account| !routes.contains_key(account))
    {
        return Err(StoreError::Corrupt(
            "local mailbox grace has no current route",
        ));
    }
    Ok(())
}

pub(crate) fn recover_stale_transport_routes(
    database: &redb::Database,
) -> Result<usize, crate::StoreError> {
    recover_stale_transport_routes_inner(database, false)
}

fn recover_stale_transport_routes_inner(
    database: &redb::Database,
    inject_fault: bool,
) -> Result<usize, crate::StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let routes = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        audit_routes(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox route startup audit failed"))?
    };
    let local_grace = {
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTE_GRACE)
            .map_err(StoreError::from)?;
        audit_grace(&table)
            .map_err(|_| StoreError::Corrupt("local mailbox grace startup audit failed"))?
    };
    if local_grace
        .keys()
        .any(|account| !routes.contains_key(account))
    {
        return Err(StoreError::Corrupt(
            "local mailbox grace has no current route",
        ));
    }
    let mut prepared = Vec::new();
    for (account_id, card) in routes {
        if exact_authority_in_read(&read, &card).is_ok() {
            continue;
        }
        if local_grace.contains_key(&account_id) {
            return Err(StoreError::Corrupt(
                "local mailbox grace authority is invalid",
            ));
        }
        if !recoverable_stale_transport_route_in_read(&read, &card)
            .map_err(|_| StoreError::Corrupt("local mailbox route authority audit failed"))?
        {
            return Err(StoreError::Corrupt(
                "local mailbox route authority audit failed",
            ));
        }
        prepared.push(
            prepare_removal_in_read(&read, account_id)
                .map_err(|_| StoreError::Corrupt("local mailbox route recovery failed"))?,
        );
    }
    drop(read);
    if prepared.is_empty() {
        return Ok(0);
    }

    let mut write = database.begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    for removal in &prepared {
        if removal.digest
            != prepared_local_route_removal_digest(removal)
                .map_err(|_| StoreError::Corrupt("local mailbox route recovery failed"))?
        {
            return Err(StoreError::Corrupt(
                "local mailbox route recovery digest is invalid",
            ));
        }
        check_guard(
            &write,
            schema::LOCAL_MAILBOX_ROUTES,
            &removal.route,
            MAX_LOCAL_ROUTE_GUARD_BYTES,
        )
        .map_err(|_| StoreError::Corrupt("local mailbox route recovery changed"))?;
        check_guard(
            &write,
            schema::LOCAL_MAILBOX_ROUTE_GRACE,
            &removal.local_grace,
            MAX_LOCAL_ROUTE_GUARD_BYTES,
        )
        .map_err(|_| StoreError::Corrupt("local mailbox route recovery changed"))?;
    }
    let revision = &prepared[0].hub_card_revision;
    check_guard(
        &write,
        schema::HUB_CARD_CURRENT,
        revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )
    .map_err(|_| StoreError::Corrupt("local mailbox route recovery changed"))?;
    for removal in &prepared {
        apply_guard(&write, schema::LOCAL_MAILBOX_ROUTES, &removal.route)
            .map_err(|_| StoreError::Corrupt("local mailbox route recovery failed"))?;
        apply_guard(
            &write,
            schema::LOCAL_MAILBOX_ROUTE_GRACE,
            &removal.local_grace,
        )
        .map_err(|_| StoreError::Corrupt("local mailbox route recovery failed"))?;
    }
    apply_guard(&write, schema::HUB_CARD_CURRENT, revision)
        .map_err(|_| StoreError::Corrupt("local mailbox route recovery failed"))?;
    if inject_fault {
        return Err(StoreError::Corrupt(
            "injected local mailbox route recovery fault",
        ));
    }
    write.commit().map_err(StoreError::from)?;
    Ok(prepared.len())
}

fn recoverable_stale_transport_route_in_read(
    read: &redb::ReadTransaction,
    card: &HubCard,
) -> Result<bool, HubCardStoreError> {
    let manifest = manifest::trusted_manifest_in_read(
        read,
        card.unsigned.account_id,
        card.unsigned.manifest_id,
    )?
    .ok_or(HubCardStoreError::AuthorityMismatch)?;
    hub_crypto::verify_hub_card(card, &manifest)?;
    let governance = governance::snapshot_in_read(read, card.unsigned.account_id)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &governance.operations)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    let authority = complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if authority.manifest() != &manifest {
        return Ok(false);
    }

    let stale = &card.unsigned.transport_binding;
    let selector = TransportBindingSelector {
        account_id: stale.unsigned.account_id,
        device_id: stale.unsigned.device_id,
        device_generation: stale.unsigned.device_generation,
    };
    let Some(selected) =
        selected_binding_in_read(read, selector).map_err(HubCardStoreError::TransportBinding)?
    else {
        return Ok(false);
    };
    prepare_selected_binding_mutation_in_read(read, &authority, &selected)
        .map_err(HubCardStoreError::TransportBinding)?;
    Ok(
        selected.unsigned.addressing_generation > stale.unsigned.addressing_generation
            && selected.unsigned.iroh_endpoint_id == stale.unsigned.iroh_endpoint_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::ManifestCatalog;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct ScriptEntropy {
        values: [[u8; 32]; 3],
        index: usize,
    }

    impl EntropySource for ScriptEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.copy_from_slice(&self.values[self.index]);
            self.index += 1;
            Ok(())
        }
    }

    struct Fixture {
        account_id: AccountId,
        device: DeviceKeyBundle,
        governance: Vec<RootGovernanceEnvelope>,
        manifest: ValidatedManifest,
        first: HubCard,
        second: HubCard,
    }

    impl Fixture {
        fn new() -> Self {
            let root = AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(
                1,
                &mut ScriptEntropy {
                    values: [[11; 32], [12; 32], [13; 32]],
                    index: 0,
                },
            )
            .unwrap();
            let binding = device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
                    addressing_generation: 1,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap();
            let mailbox = MailboxInboxId::from_bytes([15; 32]);
            let authorize = root
                .authorize_device(
                    &device,
                    binding.clone(),
                    mailbox,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let governance = vec![authorize];
            let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
            let manifest_value = complete.authority_snapshot().unwrap().manifest().clone();
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(&manifest_value, &governance)
                .unwrap();
            let manifest = catalog
                .validated_manifest(manifest_value.manifest_id)
                .unwrap();
            let card = |rotation_epoch, service_marker| {
                device
                    .sign_hub_card(HubCardUnsigned {
                        version: WireVersion::new(),
                        account_id: root.account_id(),
                        rotation_epoch,
                        signer_device_id: device.device_id(),
                        signer_device_generation: device.generation(),
                        signer_public_key: device.signing_key().public_key(),
                        transport_binding: binding.clone(),
                        manifest_id: manifest_value.manifest_id,
                        manifest_generation: manifest_value.id_body.generation,
                        inline_manifest_proof: None,
                        mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                            [service_marker; 32],
                        ),
                        mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                        mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                        mailbox_inbox_id: mailbox,
                        friend_submission_secret:
                            hub_core::wire::FriendSubmissionSecret::from_bytes([16; 16]),
                    })
                    .unwrap()
            };
            let first = card(1, 17);
            let second = card(2, 18);
            Self {
                account_id: root.account_id(),
                device,
                governance,
                manifest,
                first,
                second,
            }
        }

        fn binding(&self, endpoint: [u8; 32], generation: u32) -> TransportBinding {
            self.device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: self.account_id,
                    device_id: self.device.device_id(),
                    device_generation: self.device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes(endpoint),
                    addressing_generation: generation,
                    direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap()
        }
    }

    fn prepare(
        store: &crate::Store,
        fixture: &Fixture,
        card: &HubCard,
        now_ms: u64,
    ) -> PreparedLocalRouteMutation {
        let read = store.database().begin_read().unwrap();
        let prepared = prepare_refresh_route_in_read(
            &read,
            &fixture.manifest,
            card,
            &fixture.governance,
            now_ms,
        )
        .unwrap();
        drop(read);
        prepared
    }

    fn install_authority(store: &crate::Store, fixture: &Fixture) {
        store
            .governance()
            .merge_closure(
                &fixture.governance,
                fixture
                    .manifest
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice(),
            )
            .unwrap();
        store.manifests().put_trusted(&fixture.manifest).unwrap();
        let complete =
            validate_complete_governance(fixture.account_id, &fixture.governance).unwrap();
        let authority = complete.authority_snapshot().unwrap();
        let signer = &fixture.first.unsigned.transport_binding.unsigned;
        store
            .transport_bindings()
            .reconcile_baseline(&authority, signer.device_id, signer.device_generation)
            .unwrap();
    }

    fn commit(store: &crate::Store, prepared: &PreparedLocalRouteMutation) {
        let write = store.database().begin_write().unwrap();
        let checked = check_prepared_refresh_route_in_write(&write, prepared).unwrap();
        apply_checked_refresh_route_in_write(checked).unwrap();
        write.commit().unwrap();
    }

    #[test]
    fn prepared_local_route_uses_only_point_guards_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        {
            let store = crate::Store::open(Some(temp.path())).unwrap();
            install_authority(&store, &fixture);
            let prepared = prepare(&store, &fixture, &fixture.first, 10);
            crate::peer_governance::reset_prepared_writer_activity();
            let activity_guard = crate::peer_governance::begin_prepared_writer_activity();
            commit(&store, &prepared);
            drop(activity_guard);
            let activity = crate::peer_governance::prepared_writer_activity();
            assert!(activity.point_reads > 0);
            assert_eq!(activity.manifest_scans, 0);
            assert_eq!(activity.manifest_decodes, 0);
            assert_eq!(activity.manifest_trust_reductions, 0);
            assert_eq!(activity.manifest_quota_computations, 0);
            assert_eq!(activity.hub_card_scans, 0);
            assert_eq!(activity.hub_card_decodes, 0);
            assert_eq!(activity.hub_card_trust_reductions, 0);
        }
        let reopened = crate::Store::open(Some(temp.path())).unwrap();
        let stored = reopened
            .hub_cards()
            .local_route_card(fixture.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(stored, fixture.first);
    }

    #[test]
    fn startup_recovers_route_left_behind_newer_same_endpoint_binding() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        {
            let store = crate::Store::open(Some(temp.path())).unwrap();
            install_authority(&store, &fixture);
            let prepared = prepare(&store, &fixture, &fixture.first, 10);
            commit(&store, &prepared);
            let complete =
                validate_complete_governance(fixture.account_id, &fixture.governance).unwrap();
            store
                .transport_bindings()
                .install_update(
                    &complete.authority_snapshot().unwrap(),
                    &fixture.binding([14; 32], 2),
                )
                .unwrap();
        }

        let reopened = crate::Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened
                .hub_cards()
                .local_route_card(fixture.account_id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            reopened
                .transport_bindings()
                .get(TransportBindingSelector {
                    account_id: fixture.account_id,
                    device_id: fixture.device.device_id(),
                    device_generation: fixture.device.generation(),
                })
                .unwrap()
                .unwrap()
                .unsigned
                .addressing_generation,
            2
        );
    }

    #[test]
    fn startup_rejects_stale_route_when_endpoint_identity_changed() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        {
            let store = crate::Store::open(Some(temp.path())).unwrap();
            install_authority(&store, &fixture);
            let prepared = prepare(&store, &fixture, &fixture.first, 10);
            commit(&store, &prepared);
            let complete =
                validate_complete_governance(fixture.account_id, &fixture.governance).unwrap();
            store
                .transport_bindings()
                .install_update(
                    &complete.authority_snapshot().unwrap(),
                    &fixture.binding([99; 32], 2),
                )
                .unwrap();
        }

        assert!(matches!(
            crate::Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(
                "local mailbox route authority audit failed"
            ))
        ));
    }

    #[test]
    fn injected_recovery_fault_rolls_back_route_removal() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let store = crate::Store::open(Some(temp.path())).unwrap();
        install_authority(&store, &fixture);
        let prepared = prepare(&store, &fixture, &fixture.first, 10);
        commit(&store, &prepared);
        let complete =
            validate_complete_governance(fixture.account_id, &fixture.governance).unwrap();
        store
            .transport_bindings()
            .install_update(
                &complete.authority_snapshot().unwrap(),
                &fixture.binding([14; 32], 2),
            )
            .unwrap();

        assert!(matches!(
            recover_stale_transport_routes_inner(store.database(), true),
            Err(StoreError::Corrupt(
                "injected local mailbox route recovery fault"
            ))
        ));
        assert!(matches!(
            audit(store.database()),
            Err(StoreError::Corrupt(
                "local mailbox route authority audit failed"
            ))
        ));
        assert_eq!(recover_stale_transport_routes(store.database()).unwrap(), 1);
        assert!(audit(store.database()).is_ok());
    }

    #[test]
    fn prepared_local_route_descriptor_race_fails_before_route_write() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let store = crate::Store::open(Some(temp.path())).unwrap();
        install_authority(&store, &fixture);
        let first = prepare(&store, &fixture, &fixture.first, 10);
        commit(&store, &first);
        let second = prepare(&store, &fixture, &fixture.second, 11);
        let current_revision = second
            .hub_card_revision
            .expected
            .as_deref()
            .map(decode_current_revision)
            .transpose()
            .unwrap()
            .unwrap_or(0);
        let raced = encode_current_revision(current_revision + 1).unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::HUB_CARD_CURRENT)
            .unwrap()
            .insert(CURRENT_DESCRIPTOR_REVISION_KEY, raced.as_slice())
            .unwrap();
        write.commit().unwrap();

        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            check_prepared_refresh_route_in_write(&write, &second),
            Err(HubCardStoreError::PreparedStateChanged)
        ));
        drop(write);
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .unwrap()
                .unwrap(),
            fixture.first
        );
    }

    #[test]
    fn prepared_local_route_transport_race_fails_before_route_write() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        let store = crate::Store::open(Some(temp.path())).unwrap();
        install_authority(&store, &fixture);
        let prepared = prepare(&store, &fixture, &fixture.first, 10);
        let binding = &fixture.first.unsigned.transport_binding.unsigned;
        let selector = crate::TransportBindingSelector {
            account_id: binding.account_id,
            device_id: binding.device_id,
            device_generation: binding.device_generation,
        };
        let write = store.database().begin_write().unwrap();
        crate::transport_binding::remove_test_record_in_write(&write, selector).unwrap();
        write.commit().unwrap();

        let write = store.database().begin_write().unwrap();
        assert!(matches!(
            check_prepared_refresh_route_in_write(&write, &prepared),
            Err(HubCardStoreError::PreparedStateChanged)
        ));
    }

    #[test]
    fn prepared_local_route_abort_leaves_no_partial_state_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        {
            let store = crate::Store::open(Some(temp.path())).unwrap();
            install_authority(&store, &fixture);
            let first = prepare(&store, &fixture, &fixture.first, 10);
            commit(&store, &first);
            let second = prepare(&store, &fixture, &fixture.second, 11);
            let write = store.database().begin_write().unwrap();
            let checked = check_prepared_refresh_route_in_write(&write, &second).unwrap();
            assert_eq!(
                apply_checked_refresh_route_in_write(checked).unwrap(),
                HubCardPutOutcome::Updated
            );
            drop(write);
        }
        let reopened = crate::Store::open(Some(temp.path())).unwrap();
        let route = reopened
            .hub_cards()
            .local_route_card(fixture.account_id)
            .unwrap()
            .unwrap();
        assert_eq!(route, fixture.first);
        assert!(
            reopened
                .hub_cards()
                .mailbox_poll_routes(fixture.account_id, 12)
                .unwrap()
                .unwrap()
                .grace()
                .is_none()
        );
    }

    #[test]
    fn prepared_local_route_rejects_unpersisted_authority_across_restart() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = Fixture::new();
        {
            let store = crate::Store::open(Some(temp.path())).unwrap();
            let read = store.database().begin_read().unwrap();
            assert!(matches!(
                prepare_refresh_route_in_read(
                    &read,
                    &fixture.manifest,
                    &fixture.first,
                    &fixture.governance,
                    10,
                ),
                Err(HubCardStoreError::AuthorityMismatch)
            ));
        }
        let reopened = crate::Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened
                .hub_cards()
                .local_route_card(fixture.account_id)
                .unwrap()
                .is_none()
        );
        assert!(
            reopened
                .manifests()
                .get_trusted(fixture.account_id, fixture.manifest.manifest_id())
                .unwrap()
                .is_none()
        );
    }
}
